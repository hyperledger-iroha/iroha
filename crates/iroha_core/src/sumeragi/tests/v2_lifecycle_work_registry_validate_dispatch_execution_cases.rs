#[cfg(feature = "bls")]
#[test]
fn durable_validate_dispatch_moves_claim_to_current_external_wait_and_executes() {
    let (mut fixture, _directory, mut store, durable) = durable_validate_store_fixture(0xB0);
    let source = durable_validation_source(&mut fixture);
    let mut coordinator = claimed_durable_validate_coordinator(&fixture);
    coordinator.observed_generation.insert(source, 7);
    let mut holder = take_dispatch_registry(&mut fixture);
    let registry_before = format!("{:?}", holder.registry_for_test());
    let commitment = ValidatedBodyReceipt::for_test(durable.clone()).execution_commitment();

    let dispatch = coordinator
        .begin_durable_validate_dispatch(&mut holder, fixture.lease.clone(), &fixture.verified)
        .expect("exact claimed Validate becomes one dispatch");
    let wait = dispatch.wait_token_for_test();
    assert_eq!(wait, WaitToken::new(source, 7));
    assert!(coordinator.active_lease.is_none());
    assert_eq!(
        coordinator.records[&fixture.lease.ordinal()].state,
        LifecycleState::Waiting(wait)
    );
    assert_eq!(coordinator.observed_generation.get(&source), Some(&7));
    assert_eq!(format!("{:?}", holder.registry_for_test()), registry_before);

    let executed = dispatch
        .execute(&mut store, |_| Ok::<_, DetachedValidationError>(commitment))
        .expect("execute exact waiting Validate request");
    assert_eq!(executed.wait_token_for_test(), wait);
    assert_eq!(executed.outcome().durable_body(), &durable);
    assert_eq!(
        executed
            .outcome()
            .validated_receipt()
            .map(ValidatedBodyReceipt::execution_commitment),
        Some(commitment)
    );
    assert_eq!(format!("{:?}", holder.registry_for_test()), registry_before);
}
#[cfg(feature = "bls")]
#[test]
fn dropping_unexecuted_durable_validate_dispatch_preserves_wait_and_registry() {
    let (mut fixture, _directory, _store, _durable) = durable_validate_store_fixture(0xB1);
    let mut coordinator = claimed_durable_validate_coordinator(&fixture);
    let mut holder = take_dispatch_registry(&mut fixture);
    let registry_before = format!("{:?}", holder.registry_for_test());

    let dispatch = coordinator
        .begin_durable_validate_dispatch(&mut holder, fixture.lease.clone(), &fixture.verified)
        .expect("exact claimed Validate becomes one dispatch");
    let wait = dispatch.wait_token_for_test();
    drop(dispatch);

    assert!(coordinator.active_lease.is_none());
    assert_eq!(
        coordinator.records[&fixture.lease.ordinal()].state,
        LifecycleState::Waiting(wait)
    );
    assert_eq!(format!("{:?}", holder.registry_for_test()), registry_before);
}

#[cfg(feature = "bls")]
#[test]
fn committed_durable_validate_dispatch_cannot_mint_a_second_request() {
    let (mut fixture, _directory, _store, _durable) = durable_validate_store_fixture(0xB2);
    let mut coordinator = claimed_durable_validate_coordinator(&fixture);
    let mut holder = take_dispatch_registry(&mut fixture);
    let registry_before = format!("{:?}", holder.registry_for_test());
    let lease = fixture.lease.clone();

    let dispatch = coordinator
        .begin_durable_validate_dispatch(&mut holder, lease.clone(), &fixture.verified)
        .expect("first exact claimed Validate mints one dispatch");
    let coordinator_after = format!("{coordinator:?}");
    let Err((error, returned_lease)) =
        coordinator.begin_durable_validate_dispatch(&mut holder, lease.clone(), &fixture.verified)
    else {
        panic!("waiting Validate must not mint a second dispatch")
    };
    assert_eq!(error, DurableValidateDispatchError::StaleLease);
    assert_eq!(returned_lease, lease);
    assert_eq!(format!("{coordinator:?}"), coordinator_after);
    assert_eq!(format!("{:?}", holder.registry_for_test()), registry_before);
    drop(dispatch);
}

#[cfg(feature = "bls")]
#[test]
fn durable_validate_store_error_returns_the_exact_dispatch() {
    let (mut fixture, _directory, mut store, durable) = durable_validate_store_fixture(0xB3);
    let mut coordinator = claimed_durable_validate_coordinator(&fixture);
    let mut holder = take_dispatch_registry(&mut fixture);
    let dispatch = coordinator
        .begin_durable_validate_dispatch(&mut holder, fixture.lease.clone(), &fixture.verified)
        .expect("exact claimed Validate becomes one dispatch");
    let wait = dispatch.wait_token_for_test();
    let empty_directory = TempDir::new().expect("temporary empty Validate body store");
    let mut empty_store =
        V2BodyStore::open(empty_directory.path(), fixture.verified.context().clone())
            .expect("open empty Validate body store");

    let (error, dispatch) = dispatch
        .execute(&mut empty_store, |_| {
            Ok::<_, DetachedValidationError>(
                ValidatedBodyReceipt::for_test(durable.clone()).execution_commitment(),
            )
        })
        .expect_err("missing durable catalog row returns the dispatch");
    assert!(matches!(error, V2BodyStoreError::ReceiptMismatch));
    assert_eq!(dispatch.wait_token_for_test(), wait);

    let commitment = ValidatedBodyReceipt::for_test(durable).execution_commitment();
    let executed = dispatch
        .execute(&mut store, |_| Ok::<_, DetachedValidationError>(commitment))
        .expect("returned dispatch remains executable against its exact store");
    assert_eq!(executed.wait_token_for_test(), wait);
    assert_eq!(
        executed
            .outcome()
            .validated_receipt()
            .map(ValidatedBodyReceipt::execution_commitment),
        Some(commitment)
    );
}

#[cfg(feature = "bls")]
#[test]
fn durable_validate_dispatch_rejects_stale_foreign_and_wrong_kind_without_mutation() {
    {
        let (mut fixture, _directory, _store, _durable) = durable_validate_store_fixture(0xB4);
        let mut coordinator = claimed_durable_validate_coordinator(&fixture);
        let mut holder = take_dispatch_registry(&mut fixture);
        let coordinator_before = format!("{coordinator:?}");
        let registry_before = format!("{:?}", holder.registry_for_test());
        let mut stale = fixture.lease.clone();
        stale.id = super::super::LeaseId(stale.id().0 + 1);

        let Err((error, returned)) = coordinator.begin_durable_validate_dispatch(
            &mut holder,
            stale.clone(),
            &fixture.verified,
        ) else {
            panic!("stale lease must not mint a Validate dispatch")
        };
        assert_eq!(error, DurableValidateDispatchError::StaleLease);
        assert_eq!(returned, stale);
        assert_eq!(format!("{coordinator:?}"), coordinator_before);
        assert_eq!(format!("{:?}", holder.registry_for_test()), registry_before);
    }

    {
        let (fixture, _directory, _store, _durable) = durable_validate_store_fixture(0xB5);
        let mut coordinator = claimed_durable_validate_coordinator(&fixture);
        let mut holder = LifecycleWorkRegistryHolder::empty();
        let coordinator_before = format!("{coordinator:?}");
        let registry_before = format!("{:?}", holder.registry_for_test());
        let lease = fixture.lease.clone();

        let Err((error, returned)) = coordinator.begin_durable_validate_dispatch(
            &mut holder,
            lease.clone(),
            &fixture.verified,
        ) else {
            panic!("foreign empty registry must not mint a Validate dispatch")
        };
        assert_eq!(
            error,
            DurableValidateDispatchError::Registry(DurableValidateExecutionError::Registry(
                RegistryError::Missing
            ))
        );
        assert_eq!(returned, lease);
        assert_eq!(format!("{coordinator:?}"), coordinator_before);
        assert_eq!(format!("{:?}", holder.registry_for_test()), registry_before);
    }

    {
        let (mut fixture, _directory, _store, _durable) = durable_validate_store_fixture(0xB6);
        let mut coordinator = claimed_durable_validate_coordinator(&fixture);
        let incumbent = fixture
            .registry
            .entries
            .remove(&fixture.address)
            .expect("wrong-kind fixture removes its closed Validate");
        let ConcreteLifecycleWorkKind::DurableValidateBody(validate) = incumbent.kind else {
            unreachable!("wrong-kind fixture starts with one closed Validate")
        };
        let DurableValidateBody {
            effect, pending, ..
        } = validate;
        let pending = ConcreteLifecycleWork::from_inert_fixture_for_test(effect, pending)
            .expect("rebuild exact pending Validate work");
        assert!(
            fixture
                .registry
                .entries
                .insert(fixture.address, pending)
                .is_none()
        );
        let mut holder = take_dispatch_registry(&mut fixture);
        let coordinator_before = format!("{coordinator:?}");
        let registry_before = format!("{:?}", holder.registry_for_test());
        let lease = fixture.lease.clone();

        let Err((error, returned)) = coordinator.begin_durable_validate_dispatch(
            &mut holder,
            lease.clone(),
            &fixture.verified,
        ) else {
            panic!("pending Validate row must not cross the closed-carrier dispatch")
        };
        assert_eq!(
            error,
            DurableValidateDispatchError::Registry(DurableValidateExecutionError::WrongWorkKind)
        );
        assert_eq!(returned, lease);
        assert_eq!(format!("{coordinator:?}"), coordinator_before);
        assert_eq!(format!("{:?}", holder.registry_for_test()), registry_before);
    }
}

#[cfg(feature = "bls")]
#[test]
fn durable_validate_dispatch_rejects_a_substituted_ledger_body_frame() {
    let (mut fixture, _directory, _store, _durable) = durable_validate_store_fixture(0xBE);
    let mut coordinator = claimed_durable_validate_coordinator(&fixture);
    let metadata = coordinator
        .durable_records
        .get_mut(&fixture.lease.ordinal())
        .expect("claimed Validate retains durable metadata");
    let DurablePayloadReference::BodyFrame(mut substituted) = metadata.payload else {
        panic!("claimed Validate must retain one durable body frame")
    };
    substituted.frame = LifecycleDigest::new([0xEE; 32]);
    metadata.payload = DurablePayloadReference::BodyFrame(substituted);
    let mut holder = take_dispatch_registry(&mut fixture);
    let coordinator_before = format!("{coordinator:?}");
    let registry_before = format!("{:?}", holder.registry_for_test());
    let lease = fixture.lease.clone();

    let Err((error, returned)) =
        coordinator.begin_durable_validate_dispatch(&mut holder, lease.clone(), &fixture.verified)
    else {
        panic!("a ledger frame foreign to the installed carrier must fail closed")
    };
    assert_eq!(
        error,
        DurableValidateDispatchError::Registry(DurableValidateExecutionError::InvalidValidateShape)
    );
    assert_eq!(returned, lease);
    assert_eq!(format!("{coordinator:?}"), coordinator_before);
    assert_eq!(format!("{:?}", holder.registry_for_test()), registry_before);
}

#[cfg(feature = "bls")]
#[test]
fn durable_validate_dispatch_rejects_max_generation_and_wait_source_alias() {
    {
        let (mut fixture, _directory, _store, _durable) = durable_validate_store_fixture(0xB7);
        let source = durable_validation_source(&mut fixture);
        let mut coordinator = claimed_durable_validate_coordinator(&fixture);
        coordinator.observed_generation.insert(source, u64::MAX);
        let mut holder = take_dispatch_registry(&mut fixture);
        let coordinator_before = format!("{coordinator:?}");
        let registry_before = format!("{:?}", holder.registry_for_test());
        let lease = fixture.lease.clone();

        let Err((error, returned)) = coordinator.begin_durable_validate_dispatch(
            &mut holder,
            lease.clone(),
            &fixture.verified,
        ) else {
            panic!("maximum wait generation must not mint a Validate dispatch")
        };
        assert_eq!(error, DurableValidateDispatchError::WaitGenerationExhausted);
        assert_eq!(returned, lease);
        assert_eq!(format!("{coordinator:?}"), coordinator_before);
        assert_eq!(format!("{:?}", holder.registry_for_test()), registry_before);
    }

    {
        let (mut fixture, _directory, _store, _durable) = durable_validate_store_fixture(0xB8);
        let source = durable_validation_source(&mut fixture);
        let mut coordinator = claimed_durable_validate_coordinator(&fixture);
        let alias_ordinal = fixture.lease.ordinal() + 1000;
        let mut alias = coordinator.records[&fixture.lease.ordinal()].clone();
        alias.ordinal = alias_ordinal;
        let primary_key = alias.key;
        alias.key = super::super::LifecycleKey::new(
            primary_key.context(),
            primary_key.round(),
            primary_key.proposal_round(),
            primary_key.subject(),
            super::super::LifecyclePhase::Apply,
            primary_key.execution_commitment(),
        );
        assert_ne!(alias.key, primary_key);
        alias.state = LifecycleState::Waiting(WaitToken::new(source, 0));
        assert!(coordinator.records.insert(alias_ordinal, alias).is_none());
        let mut holder = take_dispatch_registry(&mut fixture);
        let coordinator_before = format!("{coordinator:?}");
        let registry_before = format!("{:?}", holder.registry_for_test());
        let lease = fixture.lease.clone();

        let Err((error, returned)) = coordinator.begin_durable_validate_dispatch(
            &mut holder,
            lease.clone(),
            &fixture.verified,
        ) else {
            panic!("aliased external wait source must not mint a Validate dispatch")
        };
        assert_eq!(error, DurableValidateDispatchError::AliasedWaitSource);
        assert_eq!(returned, lease);
        assert_eq!(format!("{coordinator:?}"), coordinator_before);
        assert_eq!(format!("{:?}", holder.registry_for_test()), registry_before);
    }
}

#[cfg(feature = "bls")]
#[test]
fn durable_validate_dispatch_rejects_reverse_identity_aliases() {
    {
        let (mut fixture, _directory, _store, _durable) = durable_validate_store_fixture(0xB9);
        let mut coordinator = claimed_durable_validate_coordinator(&fixture);
        let alias_key = fixture.lease.ordinal() + 1000;
        let alias = coordinator.records[&fixture.lease.ordinal()].clone();
        assert!(coordinator.records.insert(alias_key, alias).is_none());
        let mut holder = take_dispatch_registry(&mut fixture);
        let coordinator_before = format!("{coordinator:?}");
        let registry_before = format!("{:?}", holder.registry_for_test());
        let lease = fixture.lease.clone();

        let Err((error, returned)) = coordinator.begin_durable_validate_dispatch(
            &mut holder,
            lease.clone(),
            &fixture.verified,
        ) else {
            panic!("reverse internal-ordinal alias must fail before detachment")
        };
        assert_eq!(error, DurableValidateDispatchError::StaleLease);
        assert_eq!(returned, lease);
        assert_eq!(format!("{coordinator:?}"), coordinator_before);
        assert_eq!(format!("{:?}", holder.registry_for_test()), registry_before);
    }

    {
        let (mut fixture, _directory, _store, _durable) = durable_validate_store_fixture(0xBA);
        let mut coordinator = claimed_durable_validate_coordinator(&fixture);
        let key = fixture.lease.key();
        let alias_key = super::super::LifecycleKey::new(
            key.context(),
            key.round(),
            key.proposal_round(),
            key.subject(),
            super::super::LifecyclePhase::Apply,
            key.execution_commitment(),
        );
        assert_ne!(alias_key, key);
        assert!(
            coordinator
                .key_index
                .insert(alias_key, fixture.lease.ordinal())
                .is_none()
        );
        let mut holder = take_dispatch_registry(&mut fixture);
        let coordinator_before = format!("{coordinator:?}");
        let registry_before = format!("{:?}", holder.registry_for_test());
        let lease = fixture.lease.clone();

        let Err((error, returned)) = coordinator.begin_durable_validate_dispatch(
            &mut holder,
            lease.clone(),
            &fixture.verified,
        ) else {
            panic!("reverse key-index alias must fail before detachment")
        };
        assert_eq!(error, DurableValidateDispatchError::StaleLease);
        assert_eq!(returned, lease);
        assert_eq!(format!("{coordinator:?}"), coordinator_before);
        assert_eq!(format!("{:?}", holder.registry_for_test()), registry_before);
    }

    {
        let (mut fixture, _directory, _store, _durable) = durable_validate_store_fixture(0xBB);
        let mut coordinator = claimed_durable_validate_coordinator(&fixture);
        let alias_root = super::super::CausalRoot::new(LifecycleDigest::new([0xBB; 32]));
        assert_ne!(alias_root, fixture.lease.owner().causal_root());
        assert!(
            coordinator
                .owner_index
                .insert(alias_root, fixture.lease.owner())
                .is_none()
        );
        let mut holder = take_dispatch_registry(&mut fixture);
        let coordinator_before = format!("{coordinator:?}");
        let registry_before = format!("{:?}", holder.registry_for_test());
        let lease = fixture.lease.clone();

        let Err((error, returned)) = coordinator.begin_durable_validate_dispatch(
            &mut holder,
            lease.clone(),
            &fixture.verified,
        ) else {
            panic!("reverse owner-index alias must fail before detachment")
        };
        assert_eq!(error, DurableValidateDispatchError::StaleLease);
        assert_eq!(returned, lease);
        assert_eq!(format!("{coordinator:?}"), coordinator_before);
        assert_eq!(format!("{:?}", holder.registry_for_test()), registry_before);
    }

    {
        let (mut fixture, _directory, _store, _durable) = durable_validate_store_fixture(0xBC);
        let mut coordinator = claimed_durable_validate_coordinator(&fixture);
        let alias_ordinal = fixture.lease.ordinal() + 1000;
        let mut alias = coordinator.records[&fixture.lease.ordinal()].clone();
        alias.ordinal = alias_ordinal;
        alias.state = LifecycleState::Ready;
        assert!(coordinator.records.insert(alias_ordinal, alias).is_none());
        let mut holder = take_dispatch_registry(&mut fixture);
        let coordinator_before = format!("{coordinator:?}");
        let registry_before = format!("{:?}", holder.registry_for_test());
        let lease = fixture.lease.clone();

        let Err((error, returned)) = coordinator.begin_durable_validate_dispatch(
            &mut holder,
            lease.clone(),
            &fixture.verified,
        ) else {
            panic!("duplicate lifecycle record key must fail before detachment")
        };
        assert_eq!(error, DurableValidateDispatchError::StaleLease);
        assert_eq!(returned, lease);
        assert_eq!(format!("{coordinator:?}"), coordinator_before);
        assert_eq!(format!("{:?}", holder.registry_for_test()), registry_before);
    }
}

#[cfg(feature = "bls")]
#[test]
fn ready_validate_capacity_classifier_is_exact_and_drop_inert() {
    let (fixture, _directory, _store, _durable) = durable_validate_store_fixture(0xBF);
    let before = format!("{:?}", fixture.registry);
    let digest = fixture.lease.physical_slots()[&fixture.slot];

    let seal = fixture
        .registry
        .classify_ready_validate_carrier(fixture.address, digest)
        .expect("exact durable Validate carrier mints one opaque seal");
    assert!(seal.matches(
        fixture.address.owner,
        fixture.address.ordinal,
        fixture.address.slot,
        digest,
    ));
    assert!(!seal.requires_consensus_capacity());
    assert!(seal.requires_io_dispatch());
    assert_eq!(
        fixture
            .registry
            .classify_ready_validate_carrier(fixture.address, LifecycleDigest::new([0xFF; 32]),),
        Err(ReadyValidateCarrierError::Registry(
            RegistryError::DigestMismatch
        ))
    );
    assert_eq!(format!("{:?}", fixture.registry), before);

    let mut coordinator = claimed_durable_validate_coordinator(&fixture);
    coordinator.active_lease = None;
    coordinator.ready_index.insert(fixture.lease.ordinal());
    coordinator
        .records
        .get_mut(&fixture.lease.ordinal())
        .expect("exact Validate row remains installed")
        .state = LifecycleState::Ready;
    let ordinal = fixture.lease.ordinal();
    let holder = LifecycleWorkRegistryHolder::from_registry_for_test(fixture.registry);
    let coordinator_before = format!("{coordinator:?}");
    assert_eq!(
        coordinator.direct_registry_scheduler_inputs_for_test(&holder),
        Err(ProductionSchedulerInputsError::IoCapacityObservationRequired { ordinal })
    );
    assert_eq!(format!("{coordinator:?}"), coordinator_before);
}

#[cfg(feature = "bls")]
#[test]
fn validated_completion_atomically_publishes_exact_ready_carrier() {
    let WaitingDurableValidateFixture {
        fixture,
        _directory,
        mut store,
        durable,
        mut coordinator,
        mut holder,
        dispatch,
    } = waiting_durable_validate_fixture(0xC0);
    let ordinal = fixture.lease.ordinal();
    let old_digest = fixture.lease.physical_slots()[&fixture.slot];
    let wait = dispatch.wait_token_for_test();
    let before_record = coordinator.records[&ordinal].clone();
    let before_records = coordinator.records.len();
    let before_high_water = coordinator.high_water;
    let before_capacity = coordinator.capacity_used.clone();
    let before_capacity_generation = coordinator.capacity_generation.clone();
    let before_durable = coordinator.durable_records.clone();
    let before_debts = coordinator.producer_debts.clone();
    let commitment = ValidatedBodyReceipt::for_test(durable.clone()).execution_commitment();
    let executed = dispatch
        .execute(&mut store, |_| Ok::<_, DetachedValidationError>(commitment))
        .expect("execute exact successful Validate dispatch");

    let publication = coordinator
        .complete_durable_validate_dispatch(&mut holder, executed)
        .expect("publish exact successful Validate completion");
    let DurableValidateCompletionPublication::PublishedValidated(published) = publication else {
        panic!("successful body validation publishes the validated carrier")
    };
    let location = published.location_for_test();
    assert_eq!(location.address, fixture.address);
    assert_eq!(location.incumbent_digest, old_digest);
    assert_ne!(location.replacement_digest, old_digest);

    let record = &coordinator.records[&ordinal];
    assert_eq!(record.owner, fixture.lease.owner());
    assert_eq!(record.ordinal, ordinal);
    assert_eq!(record.state, LifecycleState::Ready);
    assert_eq!(record.physical_slots.len(), 1);
    assert_eq!(
        record.physical_slots.get(&fixture.slot),
        Some(&location.replacement_digest)
    );
    assert_eq!(record.episode, before_record.episode);
    assert_eq!(coordinator.records.len(), before_records);
    assert_eq!(coordinator.high_water, before_high_water);
    assert_eq!(coordinator.capacity_used, before_capacity);
    assert_eq!(coordinator.capacity_generation, before_capacity_generation);
    assert_eq!(coordinator.durable_records, before_durable);
    assert_eq!(coordinator.producer_debts, before_debts);
    assert_eq!(coordinator.observed_generation[&wait.source()], 1);
    assert!(coordinator.ready_index.contains(&ordinal));
    assert!(coordinator.active_lease.is_none());
    assert!(coordinator.ledger_store.is_none());
    assert_eq!(
        coordinator
            .attest_ready_validate_demand(&holder, ordinal)
            .expect("validated completion mints one exact scheduler attestation")
            .capacity_class(),
        None
    );
    let inputs = coordinator
        .direct_registry_scheduler_inputs_for_test(&holder)
        .expect("validated completion has no nested service episode");
    let (generations, ready) = inputs.into_parts();
    assert!(generations.is_empty());
    assert_eq!(ready.len(), 1);
    assert_eq!(ready[&ordinal].live_debts(), [0; 6]);
    let plan_inputs = super::super::SchedulerInputs::new(generations, ready)
        .expect("one unique direct validated-completion row");
    let mut planned = coordinator.clone();
    let super::super::TurnPlan::Execute(lease) = planned.plan_turn(plan_inputs) else {
        panic!("direct validated completion must be selectable")
    };
    assert_eq!(lease.ordinal(), ordinal);
    assert!(lease.output_reservation().is_none());

    assert_eq!(holder.registry_for_test().entries.len(), 1);
    let installed = &holder.registry_for_test().entries[&fixture.address];
    assert_eq!(installed.digest, location.replacement_digest);
    assert!(installed.validates_at(fixture.address));
    let ConcreteLifecycleWorkKind::DurableValidateCompletion(completion) = &installed.kind else {
        panic!("successful validation installs one closed completion carrier")
    };
    assert_eq!(completion.address, fixture.address);
    assert_eq!(completion.incumbent_digest, old_digest);
    assert!(completion.incumbent.validates(old_digest));
    assert_eq!(completion.outcome.durable_body(), &durable);
    assert_eq!(
        completion
            .outcome
            .validated_receipt()
            .map(ValidatedBodyReceipt::execution_commitment),
        Some(commitment)
    );

    let corrupt_digest = if location.replacement_digest != LifecycleDigest::new([0xE7; 32]) {
        LifecycleDigest::new([0xE7; 32])
    } else {
        LifecycleDigest::new([0xE8; 32])
    };
    holder
        .registry_for_test_mut()
        .entries
        .get_mut(&fixture.address)
        .expect("validated completion remains installed")
        .digest = corrupt_digest;
    let coordinator_before = format!("{coordinator:?}");
    let registry_before = format!("{:?}", holder.registry_for_test());
    assert_eq!(
        coordinator.direct_registry_scheduler_inputs_for_test(&holder),
        Err(ProductionSchedulerInputsError::InvalidValidateCarrier { ordinal })
    );
    assert_eq!(format!("{coordinator:?}"), coordinator_before);
    assert_eq!(format!("{:?}", holder.registry_for_test()), registry_before);
}

#[cfg(feature = "bls")]
#[test]
fn validated_completion_rejects_conflicting_inherited_commitment_intact() {
    let inherited_commitment = wire::ExecutionCommitment::without_topups_or_merge_carrier(
        Hash::new(b"inherited commitment parent"),
        Hash::new(b"inherited commitment post"),
        Hash::new(b"inherited commitment writes"),
        1,
        Hash::new(b"inherited commitment wire"),
    );
    assert!(inherited_commitment.validate().is_ok());
    let (mut fixture, _directory, mut store, durable) =
        durable_validate_store_fixture_at_view_with_commitment(0xCD, 2, Some(inherited_commitment));
    let yielded_commitment = ValidatedBodyReceipt::for_test(durable.clone()).execution_commitment();
    assert_ne!(inherited_commitment, yielded_commitment);
    let mut coordinator = claimed_durable_validate_coordinator(&fixture);
    let mut holder = take_dispatch_registry(&mut fixture);
    let dispatch = coordinator
        .begin_durable_validate_dispatch(&mut holder, fixture.lease.clone(), &fixture.verified)
        .expect("commitment-authorized Validate becomes one waiting dispatch");
    let executed = dispatch
        .execute(&mut store, |_| {
            Ok::<_, DetachedValidationError>(yielded_commitment)
        })
        .expect("body store retains the conflicting deterministic success");
    let coordinator_before = format!("{coordinator:?}");
    let registry_before = format!("{:?}", holder.registry_for_test());
    let dispatch_before = format!("{executed:?}");

    let Err((error, returned)) =
        coordinator.complete_durable_validate_dispatch(&mut holder, executed)
    else {
        panic!("inherited commitment must constrain asynchronous validation success")
    };
    assert_eq!(
        error,
        DurableValidateCompletionPublicationError::Registry(
            DurableValidateCompletionConversionError::Execution(
                DurableValidateExecutionError::ConflictingValidationCommitment
            )
        )
    );
    assert_eq!(format!("{returned:?}"), dispatch_before);
    assert_eq!(format!("{coordinator:?}"), coordinator_before);
    assert_eq!(format!("{:?}", holder.registry_for_test()), registry_before);
    assert_eq!(
        returned
            .outcome()
            .validated_receipt()
            .map(ValidatedBodyReceipt::execution_commitment),
        Some(yielded_commitment)
    );
    assert_eq!(
        returned
            .executed
            .request
            .candidate_statement
            .and_then(RuntimeCandidateSemanticStatement::execution_commitment),
        Some(inherited_commitment)
    );
}

#[cfg(feature = "bls")]
#[test]
fn rejected_completion_atomically_publishes_exact_ready_carrier() {
    let WaitingDurableValidateFixture {
        fixture,
        _directory,
        mut store,
        durable,
        mut coordinator,
        mut holder,
        dispatch,
    } = waiting_durable_validate_fixture(0xC1);
    let ordinal = fixture.lease.ordinal();
    let old_digest = fixture.lease.physical_slots()[&fixture.slot];
    let wait = dispatch.wait_token_for_test();
    let before_record = coordinator.records[&ordinal].clone();
    let before_records = coordinator.records.len();
    let before_high_water = coordinator.high_water;
    let before_capacity = coordinator.capacity_used.clone();
    let before_capacity_generation = coordinator.capacity_generation.clone();
    let before_durable = coordinator.durable_records.clone();
    let before_debts = coordinator.producer_debts.clone();
    let executed = dispatch
        .execute(&mut store, |_| {
            Err::<wire::ExecutionCommitment, _>(DetachedValidationError::Invalid(
                "deterministic rejected completion",
            ))
        })
        .expect("execute exact rejected Validate dispatch");

    let publication = coordinator
        .complete_durable_validate_dispatch(&mut holder, executed)
        .expect("publish exact rejected Validate completion");
    let DurableValidateCompletionPublication::PublishedRejected(published) = publication else {
        panic!("deterministic rejection publishes the rejected carrier")
    };
    let location = published.location_for_test();
    assert_eq!(location.address, fixture.address);
    assert_eq!(location.incumbent_digest, old_digest);
    assert_ne!(location.replacement_digest, old_digest);

    let record = &coordinator.records[&ordinal];
    assert_eq!(record.owner, fixture.lease.owner());
    assert_eq!(record.ordinal, ordinal);
    assert_eq!(record.state, LifecycleState::Ready);
    assert_eq!(record.physical_slots.len(), 1);
    assert_eq!(
        record.physical_slots.get(&fixture.slot),
        Some(&location.replacement_digest)
    );
    assert_eq!(record.episode, before_record.episode);
    assert_eq!(coordinator.records.len(), before_records);
    assert_eq!(coordinator.high_water, before_high_water);
    assert_eq!(coordinator.capacity_used, before_capacity);
    assert_eq!(coordinator.capacity_generation, before_capacity_generation);
    assert_eq!(coordinator.durable_records, before_durable);
    assert_eq!(coordinator.producer_debts, before_debts);
    assert_eq!(coordinator.observed_generation[&wait.source()], 1);
    assert!(coordinator.ready_index.contains(&ordinal));
    assert!(coordinator.ledger_store.is_none());
    let attestation = coordinator
        .attest_ready_validate_demand(&holder, ordinal)
        .expect("rejected completion mints one exact scheduler attestation");
    assert_eq!(attestation.capacity_class(), Some(CapacityClass::Consensus));
    let inputs = coordinator
        .direct_registry_scheduler_inputs_for_test(&holder)
        .expect("rejected completion has no nested service episode");
    let (generations, ready) = inputs.into_parts();
    assert!(generations.is_empty());
    assert_eq!(ready.len(), 1);
    assert_eq!(ready[&ordinal].live_debts(), [0; 6]);

    let mut stale = coordinator.clone();
    stale
        .records
        .get_mut(&ordinal)
        .expect("rejected completion row")
        .physical_slots
        .insert(fixture.slot, LifecycleDigest::new([0xEF; 32]));
    let stale_before = format!("{stale:?}");
    assert_eq!(
        stale.attest_ready_validate_demand(&holder, ordinal),
        Err(ReadyValidateDemandAttestationError::Registry(
            ReadyValidateCarrierError::Registry(RegistryError::DigestMismatch)
        ))
    );
    assert_eq!(format!("{stale:?}"), stale_before);

    let mut substituted = coordinator.clone();
    let metadata = substituted
        .durable_records
        .get_mut(&ordinal)
        .expect("rejected completion retains durable metadata");
    let DurablePayloadReference::BodyFrame(mut foreign_frame) = metadata.payload else {
        panic!("rejected completion must retain one durable body frame")
    };
    foreign_frame.manifest = LifecycleDigest::new([0xED; 32]);
    metadata.payload = DurablePayloadReference::BodyFrame(foreign_frame);
    let substituted_before = format!("{substituted:?}");
    assert_eq!(
        substituted.attest_ready_validate_demand(&holder, ordinal),
        Err(ReadyValidateDemandAttestationError::InvalidCoordinatorIndex)
    );
    assert_eq!(format!("{substituted:?}"), substituted_before);

    let inputs = super::super::SchedulerInputs::new(generations, ready)
        .expect("one unique registry-attested Ready row");
    let super::super::TurnPlan::Execute(lease) = coordinator.plan_turn(inputs) else {
        panic!("registry-attested rejected Validate must claim with its reservation")
    };
    assert_eq!(lease.ordinal(), ordinal);
    assert_eq!(
        lease
            .output_reservation()
            .map(|reservation| reservation.class()),
        Some(CapacityClass::Consensus)
    );

    assert_eq!(holder.registry_for_test().entries.len(), 1);
    let installed = &holder.registry_for_test().entries[&fixture.address];
    assert_eq!(installed.digest, location.replacement_digest);
    assert!(installed.validates_at(fixture.address));
    let ConcreteLifecycleWorkKind::DurableValidateCompletion(completion) = &installed.kind else {
        panic!("rejection installs one closed completion carrier")
    };
    assert_eq!(completion.incumbent_digest, old_digest);
    assert!(completion.incumbent.validates(old_digest));
    assert_eq!(completion.outcome.durable_body(), &durable);
    assert_eq!(
        completion.outcome.rejection_reason(),
        Some("deterministic rejected completion")
    );
    assert!(completion.outcome.validated_receipt().is_none());
}

#[cfg(feature = "bls")]
#[test]
fn ready_validate_execution_preflight_binds_closed_outcomes_and_is_drop_inert() {
    {
        let ReadyDurableValidateFixture {
            fixture,
            _directory,
            mut holder,
            lease,
            durable,
        } = ready_durable_validate_fixture(0xD0, ReadyDurableValidateFixtureOutcome::Validated);
        let before = format!("{:?}", holder.registry_for_test());
        let prepared = holder
            .registry_for_test_mut()
            .prepare_ready_durable_validate_execution(&lease, fixture.slot, &fixture.verified)
            .expect("prepare exact validated Ready carrier");
        assert_eq!(
            prepared.outcome_kind(),
            ReadyDurableValidateOutcomeKind::Validated
        );
        assert!(prepared.matches_exact_lease(&lease));
        assert!(prepared.matches_exact_durable_receipt(&durable));
        let foreign_receipt = DurableBodyReceipt::for_test(
            durable.context_id(),
            durable.round(),
            durable.subject(),
            HashOf::from_untyped_unchecked(Hash::new(b"foreign Ready Validate manifest")),
        );
        assert!(!prepared.matches_exact_durable_receipt(&foreign_receipt));
        let mut foreign_lease = lease.clone();
        foreign_lease.id = LeaseId(
            foreign_lease
                .id()
                .0
                .checked_add(1)
                .expect("fixture lease id remains bounded"),
        );
        assert!(!prepared.matches_exact_lease(&foreign_lease));
        assert!(prepared.validated_authority().is_some());
        assert!(prepared.rejected_authority().is_none());
        drop(prepared);
        assert_eq!(format!("{:?}", holder.registry_for_test()), before);
    }

    {
        let ReadyDurableValidateFixture {
            fixture,
            _directory,
            mut holder,
            lease,
            durable,
        } = ready_durable_validate_fixture(0xD1, ReadyDurableValidateFixtureOutcome::Rejected);
        let before = format!("{:?}", holder.registry_for_test());
        let prepared = holder
            .registry_for_test_mut()
            .prepare_ready_durable_validate_execution(&lease, fixture.slot, &fixture.verified)
            .expect("prepare exact rejected Ready carrier");
        assert_eq!(
            prepared.outcome_kind(),
            ReadyDurableValidateOutcomeKind::Rejected
        );
        assert!(prepared.matches_exact_durable_receipt(&durable));
        assert!(prepared.rejected_authority().is_some());
        assert!(prepared.validated_authority().is_none());
        drop(prepared);
        assert_eq!(format!("{:?}", holder.registry_for_test()), before);
    }

    {
        let ReadyDurableValidateFixture {
            fixture,
            _directory,
            mut holder,
            mut lease,
            durable: _,
        } = ready_durable_validate_fixture(0xDA, ReadyDurableValidateFixtureOutcome::Rejected);
        lease.output_reservation = None;
        let before = format!("{:?}", holder.registry_for_test());
        assert!(matches!(
            holder
                .registry_for_test_mut()
                .prepare_ready_durable_validate_execution(&lease, fixture.slot, &fixture.verified,),
            Err(ReadyDurableValidateExecutionError::InvalidLeaseShape)
        ));
        assert_eq!(format!("{:?}", holder.registry_for_test()), before);
    }

    {
        let ReadyDurableValidateFixture {
            fixture,
            _directory,
            mut holder,
            mut lease,
            durable: _,
        } = ready_durable_validate_fixture(0xDB, ReadyDurableValidateFixtureOutcome::Validated);
        lease.output_reservation = Some(super::super::schema::LeaseCapacityReservation::new(
            CapacityClass::Consensus,
            0,
        ));
        let before = format!("{:?}", holder.registry_for_test());
        assert!(matches!(
            holder
                .registry_for_test_mut()
                .prepare_ready_durable_validate_execution(&lease, fixture.slot, &fixture.verified,),
            Err(ReadyDurableValidateExecutionError::InvalidLeaseShape)
        ));
        assert_eq!(format!("{:?}", holder.registry_for_test()), before);
    }
}

#[cfg(feature = "bls")]
fn open_empty_ready_validate_adapter(
    fixture: &DurableValidateFixture,
    marker: u8,
) -> (TempDir, std::path::PathBuf, SumeragiV2Adapter) {
    let AdapterEffect::ValidateBody { tag, .. } = &fixture.effect else {
        unreachable!("Ready fixture retains one Validate effect")
    };
    let directory = TempDir::new().expect("temporary empty Ready Validate adapter");
    let wal_path = directory.path().join("safety.wal");
    let (adapter, startup) = SumeragiV2Adapter::open(
        &wal_path,
        fixture.verified.clone(),
        Some(0),
        tag.generation(),
        [marker; 32],
        AdapterFingerprints {
            node: Hash::new([marker, 0xA1]),
            build: Hash::new([marker, 0xA2]),
            config: Hash::new([marker, 0xA3]),
        },
        DeferredAdmissionOrdinalSource::new(1),
    )
    .expect("open empty Ready Validate adapter");
    assert!(startup.is_empty());
    (directory, wal_path, adapter)
}

#[cfg(feature = "bls")]
fn assert_empty_ready_validate_adapter_unchanged(
    adapter: &mut SumeragiV2Adapter,
    wal_path: &std::path::Path,
    round: wire::ConsensusRound,
    subject: wire::BlockSubject,
    status_before: &wire::SumeragiV2Status,
    fence_before: u64,
    wal_before: &[u8],
) {
    assert_eq!(
        &adapter.status().expect("read unchanged adapter status"),
        status_before
    );
    assert_eq!(adapter.reducer_fence_generation(), fence_before);
    assert_eq!(
        adapter.body_state_for_test(round, subject),
        reducer::BodyState::Missing
    );
    assert!(!adapter.has_registered_manifest_for_test(round, subject));
    let wal_after = std::fs::read(wal_path).expect("read unchanged Ready Validate WAL");
    assert_eq!(wal_after.as_slice(), wal_before);
}

#[cfg(feature = "bls")]
#[test]
fn local_ready_validate_success_preflight_stages_manifest_drop_inertly() {
    let ReadyDurableValidateFixture {
        fixture,
        _directory,
        mut holder,
        lease,
        durable,
    } = ready_local_durable_validate_fixture_at_view(
        0xE6,
        0,
        ReadyDurableValidateFixtureOutcome::Validated,
    );
    let AdapterEffect::ValidateBody { round, subject, .. } = &fixture.effect else {
        unreachable!("local Ready fixture retains one Validate effect")
    };
    let (round, subject) = (*round, *subject);
    let (_adapter_directory, wal_path, mut adapter) =
        open_empty_ready_validate_adapter(&fixture, 0xE6);
    let status_before = adapter.status().expect("read empty adapter status");
    let fence_before = adapter.reducer_fence_generation();
    let wal_before = std::fs::read(&wal_path).expect("read empty Ready Validate WAL");
    let registry_before = format!("{:?}", holder.registry_for_test());
    assert!(!adapter.has_registered_manifest_for_test(round, subject));

    let mut prepared = holder
        .registry_for_test_mut()
        .prepare_ready_durable_validate_execution(&lease, fixture.slot, &fixture.verified)
        .expect("prepare local validated Ready carrier");
    let catalog_receipt = prepared
        .take_validated_catalog_authority()
        .expect("local validated Ready carrier owns one catalog authority")
        .into_validated_receipt();
    assert_eq!(catalog_receipt.durable(), &durable);
    assert!(prepared.take_validated_catalog_authority().is_none());
    assert!(prepared.project_local_proposal_ready().is_some());
    assert_eq!(
        prepared
            .preflight_adapter_publication_kind(&mut adapter)
            .expect("stage the local manifest for validated preflight"),
        ReadyDurableValidateAdapterPublicationKind::ValidatedInactive
    );
    assert_empty_ready_validate_adapter_unchanged(
        &mut adapter,
        &wal_path,
        round,
        subject,
        &status_before,
        fence_before,
        &wal_before,
    );

    let preview = prepared
        .prepare_adapter_preview(&mut adapter)
        .unwrap_or_else(|_| panic!("prepare local validated adapter preview"));
    drop(preview);
    assert_empty_ready_validate_adapter_unchanged(
        &mut adapter,
        &wal_path,
        round,
        subject,
        &status_before,
        fence_before,
        &wal_before,
    );
    assert_eq!(format!("{:?}", holder.registry_for_test()), registry_before);
}

#[cfg(feature = "bls")]
#[test]
fn local_ready_validate_rejection_preflight_stages_manifest_drop_inertly() {
    let ReadyDurableValidateFixture {
        fixture,
        _directory,
        mut holder,
        lease,
        durable: _,
    } = ready_local_durable_validate_fixture_at_view(
        0xE7,
        0,
        ReadyDurableValidateFixtureOutcome::Rejected,
    );
    let AdapterEffect::ValidateBody { round, subject, .. } = &fixture.effect else {
        unreachable!("local Ready fixture retains one Validate effect")
    };
    let (round, subject) = (*round, *subject);
    let (_adapter_directory, wal_path, mut adapter) =
        open_empty_ready_validate_adapter(&fixture, 0xE7);
    let status_before = adapter.status().expect("read empty adapter status");
    let fence_before = adapter.reducer_fence_generation();
    let wal_before = std::fs::read(&wal_path).expect("read empty Ready Validate WAL");
    let registry_before = format!("{:?}", holder.registry_for_test());

    let mut prepared = holder
        .registry_for_test_mut()
        .prepare_ready_durable_validate_execution(&lease, fixture.slot, &fixture.verified)
        .expect("prepare local rejected Ready carrier");
    assert!(prepared.take_validated_catalog_authority().is_none());
    assert!(prepared.project_local_proposal_ready().is_none());
    assert_eq!(
        prepared
            .preflight_adapter_publication_kind(&mut adapter)
            .expect("stage the local manifest for rejected preflight"),
        ReadyDurableValidateAdapterPublicationKind::RejectedInactive
    );
    assert_empty_ready_validate_adapter_unchanged(
        &mut adapter,
        &wal_path,
        round,
        subject,
        &status_before,
        fence_before,
        &wal_before,
    );

    let preview = prepared
        .prepare_adapter_preview(&mut adapter)
        .unwrap_or_else(|_| panic!("prepare local rejected adapter preview"));
    drop(preview);
    assert_empty_ready_validate_adapter_unchanged(
        &mut adapter,
        &wal_path,
        round,
        subject,
        &status_before,
        fence_before,
        &wal_before,
    );
    assert_eq!(format!("{:?}", holder.registry_for_test()), registry_before);
}

#[cfg(feature = "bls")]
#[test]
fn remote_ready_validate_preflight_still_requires_registered_manifest() {
    let ReadyDurableValidateFixture {
        fixture,
        _directory,
        mut holder,
        lease,
        durable,
    } = ready_durable_validate_fixture_at_view(
        0xE8,
        0,
        ReadyDurableValidateFixtureOutcome::Validated,
    );
    let AdapterEffect::ValidateBody { round, subject, .. } = &fixture.effect else {
        unreachable!("remote Ready fixture retains one Validate effect")
    };
    let (round, subject) = (*round, *subject);
    let (_adapter_directory, wal_path, mut adapter) =
        open_empty_ready_validate_adapter(&fixture, 0xE8);
    let status_before = adapter.status().expect("read empty adapter status");
    let fence_before = adapter.reducer_fence_generation();
    let wal_before = std::fs::read(&wal_path).expect("read empty Ready Validate WAL");
    let registry_before = format!("{:?}", holder.registry_for_test());

    let mut prepared = holder
        .registry_for_test_mut()
        .prepare_ready_durable_validate_execution(&lease, fixture.slot, &fixture.verified)
        .expect("prepare remote validated Ready carrier");
    let catalog_receipt = prepared
        .take_validated_catalog_authority()
        .expect("remote validated Ready carrier owns one catalog authority")
        .into_validated_receipt();
    assert_eq!(catalog_receipt.durable(), &durable);
    assert!(prepared.take_validated_catalog_authority().is_none());
    assert!(prepared.project_local_proposal_ready().is_none());
    assert!(matches!(
        prepared.preflight_adapter_publication_kind(&mut adapter),
        Err(AdapterError::MissingManifest)
    ));
    drop(prepared);
    assert_empty_ready_validate_adapter_unchanged(
        &mut adapter,
        &wal_path,
        round,
        subject,
        &status_before,
        fence_before,
        &wal_before,
    );
    assert_eq!(format!("{:?}", holder.registry_for_test()), registry_before);
}

#[cfg(feature = "bls")]
#[test]
fn local_proposal_intent_live_wal_sign_is_typed_dispatched_once_and_prepares_successors() {
    let handle = std::thread::Builder::new()
        .name("local-proposal-intent-live-wal-sign".to_owned())
        .stack_size(32 * 1024 * 1024)
        .spawn(local_proposal_intent_live_wal_sign_fixture)
        .expect("spawn local ProposalIntent live-WAL Sign fixture");
    if let Err(payload) = handle.join() {
        std::panic::resume_unwind(payload);
    }
}

#[cfg(feature = "bls")]
#[allow(clippy::too_many_lines)]
fn local_proposal_intent_live_wal_sign_fixture() {
    let marker = 0xDE;
    let ReadyDurableValidateFixture {
        fixture,
        _directory,
        mut holder,
        lease,
        durable: _,
    } = ready_local_durable_validate_fixture_at_view(
        marker,
        0,
        ReadyDurableValidateFixtureOutcome::Validated,
    );
    let AdapterEffect::ValidateBody { tag, .. } = &fixture.effect else {
        unreachable!("local ProposalIntent fixture retains one Validate effect")
    };
    let tag = *tag;
    let prepared = holder
        .registry_for_test_mut()
        .prepare_ready_durable_validate_execution(&lease, fixture.slot, &fixture.verified)
        .expect("prepare exact local validated carrier");
    let local = prepared
        .project_local_proposal_ready()
        .expect("local validated carrier projects its exact runtime handoff");

    let adapter_directory = TempDir::new().expect("temporary local ProposalIntent WAL");
    let wal_path = adapter_directory.path().join("safety.wal");
    let local_validator = fixture.verified.context().leader(0);
    let (adapter, startup) = SumeragiV2Adapter::open(
        &wal_path,
        fixture.verified.clone(),
        Some(local_validator),
        tag.generation(),
        [marker; 32],
        AdapterFingerprints {
            node: Hash::new(b"live local ProposalIntent node"),
            build: Hash::new(b"live local ProposalIntent build"),
            config: Hash::new(b"live local ProposalIntent config"),
        },
        DeferredAdmissionOrdinalSource::new(
            lease
                .ordinal()
                .checked_add(1)
                .expect("local Proposal lifecycle ordinal remains representable"),
        ),
    )
    .expect("open local ProposalIntent adapter");
    assert!(startup.is_empty());
    let now = std::time::Instant::now();
    let lifecycle_ordinals =
        crate::sumeragi::v2_runtime::RuntimeLifecycleOrdinalSource::after_high_watermark(0);
    let lifecycle_ordinal_observer = lifecycle_ordinals.clone();
    let (mut runtime, startup) =
        crate::sumeragi::v2_runtime::SerializedV2Runtime::new_with_lifecycle_ordinals(
            adapter,
            startup,
            now,
            std::time::Duration::from_secs(10),
            crate::sumeragi::v2_runtime::RuntimeQueueConfig::new(8, 2, 2),
            lifecycle_ordinals,
        )
        .expect("wrap local ProposalIntent adapter");
    assert!(startup.is_empty());
    runtime
        .arm_live_clocks(now)
        .expect("arm local ProposalIntent runtime clocks");
    let local_publication = (
        local
            .command_identity()
            .expect("local ProposalReady handoff retains its exact runtime identity"),
        local.lifecycle_ordinal(),
    );
    assert!(matches!(
        runtime
            .preflight_ready_durable_validate_adapter_publication(
                &prepared,
                Some(local_publication),
            )
            .expect("preflight the exact local Ready Validate publication"),
        ReadyDurableValidateAdapterPublicationKind::ValidatedInactive
            | ReadyDurableValidateAdapterPublicationKind::ValidatedNoEffect
    ));
    let published = local
        .publish_into_runtime(&mut runtime)
        .unwrap_or_else(|_| panic!("publish exact local-proposal runtime handoff"));
    let physical_admission_ordinal = lease
        .ordinal()
        .checked_add(1)
        .expect("local Proposal lifecycle successor remains representable");
    assert_eq!(
        lifecycle_ordinal_observer
            .next_ordinal_for_test()
            .expect("inspect adopted local Proposal lifecycle ordinal"),
        Some(
            physical_admission_ordinal
                .checked_add(1)
                .expect("local Proposal physical successor remains representable")
        )
    );
    let (command_identity, ready_replay) = published.into_entry();
    let crate::sumeragi::v2_runtime::RuntimeStep::Advanced(effects) = runtime
        .step(now)
        .expect("execute the exact local ProposalReady command")
    else {
        panic!("local ProposalReady command unexpectedly idled")
    };
    let scheduler = runtime
        .take_last_scheduler_ownership()
        .expect("local ProposalReady publishes scheduler ownership");
    let crate::sumeragi::v2_runtime::RuntimeSelectedCandidateOwnership::Exact(candidate) =
        scheduler.candidate
    else {
        panic!("local ProposalReady scheduler retains one exact FIFO candidate")
    };
    assert_eq!(
        candidate.kind,
        crate::sumeragi::v2_runtime::RuntimeCommandKind::LocalProposalReady
    );
    assert_eq!(candidate.lifecycle_ordinal, lease.ordinal());
    assert_eq!(candidate.admission_ordinal, physical_admission_ordinal);
    let ownership = runtime
        .take_effect_ownership(effects.len())
        .expect("local ProposalIntent retains positional effect ownership");
    let [proposal_ownership] = ownership.as_slice() else {
        panic!("local ProposalIntent must emit one owned Sign")
    };
    let [proposal_effect] = effects.as_slice() else {
        panic!("local ProposalIntent must emit one Sign")
    };
    assert!(matches!(
        proposal_effect,
        AdapterEffect::Sign {
            request: SignRequest::Proposal(proposal),
            ..
        } if proposal.signature.is_empty()
    ));
    let handoff = runtime
        .take_live_proposal_intent_wal_sign(&effects)
        .expect("consume exact post-fsync ProposalIntent sidecar")
        .expect("local ProposalIntent emits one WAL Sign sidecar");
    let intent = ready_replay
        .bind_proposal_intent(command_identity, proposal_effect, proposal_ownership)
        .expect("local replay lineage binds the exact ProposalIntent");
    let pending = handoff
        .join_local_proposal(intent)
        .unwrap_or_else(|_| panic!("join the local lineage to its live WAL Sign"));
    let mut context_id = [0_u8; 32];
    context_id.copy_from_slice(fixture.verified.context().id().0.as_ref());
    let prepared = pending
        .prepare(
            LifecycleContext::new(
                LifecycleDigest::new(context_id),
                fixture.verified.context().height,
            ),
            &fixture.verified,
        )
        .unwrap_or_else(|_| panic!("prepare exact local live-WAL admission"));
    let active_context = LifecycleContext::new(
        prepared.candidate.key.context(),
        prepared.candidate.key.round().height(),
    );
    let mut coordinator = LifecycleCoordinator::new(
        active_context,
        0,
        CapacityGeometry::new(CapacityClass::ALL.into_iter().map(|class| (class, 64))),
    );
    let ledger_directory = TempDir::new().expect("temporary local Proposal Sign ledger");
    coordinator
        .attach_empty_test_ledger(ledger_directory.path())
        .expect("attach local Proposal Sign LedgerV1");
    let mut registry = LifecycleWorkRegistryHolder::empty();
    let super::super::concrete_admission::AdapterEffectAdmissionTransaction::Admitted(
        AdmissionDecision::Admitted {
            owner,
            ordinal,
            producer_turn_ordinal: None,
        },
    ) = coordinator.admit_prepared_lifecycle(&mut registry, prepared)
    else {
        panic!("local ProposalIntent must install one new Ready SignProposal")
    };
    let record = coordinator.records[&ordinal].clone();
    assert_eq!(record.owner, owner);
    assert_eq!(record.work_class, LifecycleWorkClass::SignProposal);
    assert_eq!(record.stage.kind(), LifecycleStageKind::SignProposal);
    let (&slot, &digest) = record
        .physical_slots
        .first_key_value()
        .expect("local Proposal Sign owns one Effect slot");
    let address = ConcreteWorkAddress::new(owner, ordinal, slot)
        .expect("local Proposal Sign has one concrete address");
    let installed = &registry.registry_for_test().entries[&address];
    assert_eq!(installed.digest, digest);
    assert!(matches!(
        &installed.kind,
        ConcreteLifecycleWorkKind::DurableLiveWalSign(sign)
            if matches!(&sign.origin, DurableLiveWalSignOriginV1::LocalProposal)
                && sign.dispatch_key.is_none()
    ));
    assert!(!matches!(
        &installed.kind,
        ConcreteLifecycleWorkKind::PendingAdapter { .. }
    ));
    let _ = registry
        .registry_for_test()
        .attest_ready_recovered_lifecycle_sign(&coordinator, ordinal)
        .expect("local Proposal Sign has one typed Ready attestation");

    let sign_lease = TurnLease {
        id: LeaseId(1),
        ordinal,
        owner,
        key: record.key,
        work_class: record.work_class,
        stage: record.stage,
        rank: super::super::SchedulerRank::new(0, 0, 0, 0, 0, 0, 0, 0),
        physical_slots: record.physical_slots,
        output_reservation: Some(super::super::schema::LeaseCapacityReservation::new(
            CapacityClass::Consensus,
            0,
        )),
    };
    coordinator.ready_index.remove(&ordinal);
    coordinator
        .records
        .get_mut(&ordinal)
        .expect("local Proposal Sign row remains installed")
        .state = LifecycleState::Claimed(sign_lease.id());
    coordinator.active_lease = Some(sign_lease.clone());
    let prepared_dispatch = registry
        .registry_for_test_mut()
        .prepare_recovered_lifecycle_sign_dispatch(&coordinator, &sign_lease)
        .expect("project local Proposal Sign exactly once");
    let dispatch_key = prepared_dispatch.dispatch_key();
    let task = prepared_dispatch.commit_for_worker();
    assert_eq!(task.dispatch_key(), dispatch_key);
    assert!(matches!(
        registry
            .registry_for_test_mut()
            .prepare_recovered_lifecycle_sign_dispatch(&coordinator, &sign_lease),
        Err(RecoveredLifecycleSignDispatchProjectionErrorV1::AlreadyDispatched)
    ));

    let AdapterEffect::Sign {
        tag: sign_tag,
        request,
    } = proposal_effect.clone()
    else {
        unreachable!("local ProposalIntent retains one Proposal Sign")
    };
    let keys = durable_store_keys(marker);
    let signer = usize::try_from(local_validator).expect("local leader index is representable");
    let signature =
        iroha_crypto::Signature::try_new(keys[signer].private_key(), &request.signature_preimage())
            .expect("sign exact local Proposal task");
    let payload = encode_payload(
        fixture.verified.context(),
        fixture.manifest.round,
        fixture.manifest.subject,
        &fixture.canonical_wire,
    )
    .expect("restore exact local Proposal payload");
    let authority =
        crate::sumeragi::v2_worker::RecoveredLifecycleSignAdapterCompletionAuthorityV1::for_test(
            ordinal,
            sign_tag,
            request,
            signature.payload().to_vec(),
            Some(payload),
            RecoveredLifecycleSignClassV1::ControlProposal,
        );
    let unrelated_subject = wire::BlockSubject {
        parent_block_hash: None,
        block_hash: HashOf::from_untyped_unchecked(Hash::new(
            b"unrelated queued application completion block",
        )),
        payload_hash: Hash::new(b"unrelated queued application completion payload"),
    };
    runtime
        .enqueue_application_completed(tag, unrelated_subject)
        .expect("queue one unrelated application completion");
    let queue_now = std::time::Instant::now();
    let queue_before = runtime.queue_snapshot(queue_now);
    assert_eq!(runtime.queued_commands(), 1);
    let preview = runtime
        .prepare_recovered_lifecycle_sign_completion(authority)
        .expect("preview exact signed local Proposal ahead of queued ingress");
    assert_eq!(
        preview.shape(),
        crate::sumeragi::v2::RecoveredLifecycleSignAdapterSuccessorShapeV1::ProposalPrepareWal
    );
    assert_eq!(
            preview.settlement_family(),
            Some(
                crate::sumeragi::v2::RecoveredLifecycleSignAdapterSettlementFamilyV1::ProposalPrepareWal
            )
        );
    drop(preview);
    assert_eq!(runtime.queued_commands(), 1);
    assert_eq!(runtime.queue_snapshot(queue_now), queue_before);
}

#[cfg(feature = "bls")]
#[allow(clippy::too_many_lines)]
fn assert_ready_validate_vote_sign_live_transaction(
    attach_ledger: bool,
    sign_phase: wire::GlobalPhase,
) {
    assert!(matches!(
        sign_phase,
        wire::GlobalPhase::Prepare | wire::GlobalPhase::Commit
    ));
    let marker = match sign_phase {
        wire::GlobalPhase::Prepare => 0xDF,
        wire::GlobalPhase::Commit => 0xE0,
    };
    let ReadyDurableValidateFixture {
        fixture,
        _directory,
        holder: _,
        lease: _,
        durable,
    } = ready_durable_validate_fixture_at_view(
        marker,
        0,
        ReadyDurableValidateFixtureOutcome::Validated,
    );
    let (tag, round, subject) = match &fixture.effect {
        AdapterEffect::ValidateBody {
            tag,
            round,
            subject,
        } => (*tag, *round, *subject),
        _ => unreachable!("Ready fixture retains one Validate effect"),
    };
    let adapter_directory = TempDir::new().expect("temporary Ready Validate adapter");
    let wal_path = adapter_directory.path().join("safety.wal");
    let (mut adapter, startup) = SumeragiV2Adapter::open(
        &wal_path,
        fixture.verified.clone(),
        Some(0),
        tag.generation(),
        [0xE0; 32],
        AdapterFingerprints {
            node: Hash::new(b"Ready Validate registry join node"),
            build: Hash::new(b"Ready Validate registry join build"),
            config: Hash::new(b"Ready Validate registry join config"),
        },
        DeferredAdmissionOrdinalSource::new(1),
    )
    .expect("open exact Ready Validate adapter");
    assert!(startup.is_empty());

    let proposal = wire::Proposal {
        round,
        proposer: fixture.verified.context().leader(round.view),
        subject,
        manifest: fixture.manifest.clone(),
        justification: wire::ProposalJustification::ParentCommit(wire::ParentCommitJustification {
            certificate: None,
        }),
        signature: vec![marker],
    };
    let fetch = adapter
        .receive_authenticated(AuthenticatedConsensusMessage::for_test(
            wire::ConsensusMessageV2::new(wire::ConsensusMessageV2Payload::Proposal(
                proposal.clone(),
            )),
        ))
        .expect("admit exact Ready Validate proposal")
        .into_effects();
    assert!(matches!(
        fetch.as_slice(),
        [AdapterEffect::FetchBody {
            tag: effect_tag,
            manifest: Some(effect_manifest),
            ..
        }] if *effect_tag == tag && effect_manifest == &fixture.manifest
    ));
    let stored = adapter
        .body_available(tag, fixture.manifest.clone())
        .expect("advance exact Ready Validate body to Store")
        .into_effects();
    assert!(matches!(
        stored.as_slice(),
        [AdapterEffect::StoreBody {
            tag: effect_tag,
            round: effect_round,
            subject: effect_subject,
        }] if *effect_tag == tag && *effect_round == round && *effect_subject == subject
    ));
    let validate = adapter
        .body_stored(tag, round, subject, &durable)
        .expect("advance exact Ready Validate body to Validate")
        .into_effects();
    assert!(matches!(
        validate.as_slice(),
        [AdapterEffect::ValidateBody {
            tag: effect_tag,
            round: effect_round,
            subject: effect_subject,
        }] if *effect_tag == tag && *effect_round == round && *effect_subject == subject
    ));

    let validated_receipt = ValidatedBodyReceipt::for_test(durable.clone());
    if sign_phase == wire::GlobalPhase::Commit {
        let prepare = wire::QuorumCertificate {
            round,
            proposal_round: round,
            phase: wire::GlobalPhase::Prepare,
            subject,
            execution_commitment: validated_receipt.execution_commitment(),
            signers: vec![0, 1, 2],
            aggregate_signature: vec![marker; 96],
        };
        let observed = adapter
            .receive_authenticated(AuthenticatedConsensusMessage::for_test(
                wire::ConsensusMessageV2::new(wire::ConsensusMessageV2Payload::QuorumCertificate(
                    prepare,
                )),
            ))
            .expect("register exact concurrent PrepareQC");
        assert!(observed.effects().is_empty());
    }
    let mut holder = LifecycleWorkRegistryHolder::empty();
    let (lease, slot, coordinator_candidate) = holder
        .install_remote_proposal_validate_completion_for_test(
            &fixture.verified,
            tag,
            proposal,
            fixture.manifest.clone(),
            validated_receipt,
        );
    let registry_before = format!("{:?}", holder.registry_for_test());
    let prepared = holder
        .registry_for_test_mut()
        .prepare_ready_durable_validate_execution(&lease, slot, &fixture.verified)
        .expect("prepare exact Ready Validate registry carrier");
    let preview = prepared
        .prepare_adapter_preview(&mut adapter)
        .unwrap_or_else(|_| panic!("join exact registry carrier to adapter preview"));
    let wal_before = std::fs::read(&wal_path).expect("read empty Ready Validate WAL");
    let persisted = preview
        .seal_live_wal_validate_sign()
        .unwrap_or_else(|_| panic!("seal exact Ready Validate Sign to real WAL"));
    let wal_after = std::fs::read(&wal_path).expect("read persisted Ready Validate WAL");
    assert!(wal_after.len() > wal_before.len());

    let active_context = LifecycleContext::new(
        coordinator_candidate.key.context(),
        coordinator_candidate.key.round().height(),
    );
    let mut coordinator = LifecycleCoordinator::new(
        active_context,
        0,
        CapacityGeometry::new(CapacityClass::ALL.into_iter().map(|class| (class, 64))),
    );
    assert!(matches!(
        coordinator.reduce_admit(AdmissionRequest::Candidate(coordinator_candidate)),
        AdmissionDecision::Admitted {
            owner,
            ordinal,
            producer_turn_ordinal: None,
        } if owner == lease.owner() && ordinal == lease.ordinal()
    ));
    coordinator.ready_index.remove(&lease.ordinal());
    let parent = coordinator
        .records
        .get_mut(&lease.ordinal())
        .expect("admitted Validate parent");
    parent.physical_slots = lease.physical_slots().clone();
    parent.state = LifecycleState::Claimed(lease.id());
    coordinator.active_lease = Some(lease.clone());
    if !attach_ledger {
        let result = coordinator.prepare_sealed_validate_sign_transition(
            &lease,
            &fixture.verified,
            persisted,
        );
        assert!(result.is_err());
        drop(result);
        assert!(coordinator.ledger_store.is_none());
        assert_eq!(
            coordinator.records[&lease.ordinal()].state,
            LifecycleState::Claimed(lease.id())
        );
        assert_eq!(format!("{:?}", holder.registry_for_test()), registry_before);
        assert_eq!(
            std::fs::read(&wal_path).expect("read WAL after missing-store rejection"),
            wal_after
        );
        assert!(matches!(
            adapter.body_available(tag, fixture.manifest.clone()),
            Err(AdapterError::FailClosed)
        ));
        return;
    }
    let ledger_directory = TempDir::new().expect("temporary live publication ledger");
    coordinator
        .attach_empty_test_ledger(ledger_directory.path())
        .expect("attach exact current LedgerV1");

    coordinator
        .prepare_sealed_validate_sign_transition(&lease, &fixture.verified, persisted)
        .unwrap_or_else(|_| panic!("stage exact sealed Validate-to-Vote transaction"))
        .persist_and_publish()
        .unwrap_or_else(|_| panic!("fsync and publish exact live Validate-to-Vote cut"));

    let child_ordinal = lease.ordinal() + 1;
    let child_slot = PhysicalSlotId::for_capacity(CapacityClass::Effect, 0);
    let child_address = ConcreteWorkAddress::new(lease.owner(), child_ordinal, child_slot)
        .expect("exact live Sign child address");
    assert_ne!(format!("{:?}", holder.registry_for_test()), registry_before);
    assert_eq!(holder.registry_for_test().entries.len(), 1);
    let child_work = holder
        .registry_for_test()
        .entries
        .get(&child_address)
        .expect("reserved Sign child is installed");
    assert!(child_work.validate_exact());
    assert_eq!(child_work.causal_root(), lease.owner().causal_root());
    assert!(matches!(
        &child_work.kind,
        ConcreteLifecycleWorkKind::DurableLiveWalSign(sign)
            if matches!(
                &sign.admission.bound.effect,
                AdapterEffect::Sign {
                    request: SignRequest::Vote(vote),
                    ..
                } if vote.phase == sign_phase
            )
                && sign.dispatch_key.is_none()
    ));
    let child_sign_effect = match &child_work.kind {
        ConcreteLifecycleWorkKind::DurableLiveWalSign(sign) => sign.admission.bound.effect.clone(),
        _ => unreachable!("reserved Validate successor remains one live-WAL Sign"),
    };
    assert_eq!(
        coordinator.records[&lease.ordinal()].state,
        LifecycleState::Terminal(TerminalOutcome::Advanced)
    );
    let expected_edge = match sign_phase {
        wire::GlobalPhase::Prepare => {
            super::super::schema::DurableContinuationEdge::ValidateToSignPrepare
        }
        wire::GlobalPhase::Commit => {
            super::super::schema::DurableContinuationEdge::ValidateToSignCommit
        }
    };
    assert_eq!(
        coordinator.durable_records[&lease.ordinal()].continuation,
        super::super::schema::DurableContinuation::successor(expected_edge, child_ordinal)
    );
    assert_eq!(
        coordinator.records[&child_ordinal].state,
        LifecycleState::Ready
    );
    assert_eq!(
        coordinator.records[&child_ordinal].stage.kind(),
        match sign_phase {
            wire::GlobalPhase::Prepare => LifecycleStageKind::SignPrepareVote,
            wire::GlobalPhase::Commit => LifecycleStageKind::SignCommitVote,
        }
    );
    assert!(
        holder
            .registry_for_test()
            .exactly_covers_all_live_work(&fixture.verified, &coordinator)
    );
    let exact_replay = coordinator.durable_records[&child_ordinal]
        .replay_authority
        .clone();
    let foreign_replay = exact_replay
        .with_foreign_origin_generation_for_test()
        .expect("live WAL Sign replay supports a foreign-generation negative fixture");
    let child = &coordinator.records[&child_ordinal];
    let child_metadata = &coordinator.durable_records[&child_ordinal];
    assert!(foreign_replay.structurally_matches_record(
        coordinator.active_context,
        child.key,
        child.work_class,
        child.stage,
        child_metadata.payload,
    ));
    coordinator
        .durable_records
        .get_mut(&child_ordinal)
        .expect("live Sign metadata")
        .replay_authority = foreign_replay;
    assert!(
        !holder
            .registry_for_test()
            .exactly_covers_all_live_work(&fixture.verified, &coordinator)
    );
    coordinator
        .durable_records
        .get_mut(&child_ordinal)
        .expect("live Sign metadata")
        .replay_authority = exact_replay;
    assert!(coordinator.active_lease.is_none());
    assert!(adapter.signature_fence_is_active());
    assert!(matches!(
        adapter.signature_fence_identity(),
        Some((identity_tag, reducer::SignableMessage::Vote(vote)))
            if identity_tag == tag
                && vote.phase()
                    == match sign_phase {
                        wire::GlobalPhase::Prepare => reducer::Phase::Prepare,
                        wire::GlobalPhase::Commit => reducer::Phase::Commit,
                    }
    ));
    let (_, reopened) =
        super::super::ledger::LifecycleLedgerStoreV1::open(ledger_directory.path(), active_context)
            .expect("reopen exact committed LedgerV1");
    assert_eq!(reopened.high_water(), child_ordinal);
    assert_eq!(reopened.records().len(), 2);
    assert_eq!(
        reopened.records()[0].terminal(),
        Some(Some(TerminalOutcome::Advanced))
    );
    assert_eq!(
        reopened.records()[0].continuation(),
        Some(super::super::schema::DurableContinuation::successor(
            expected_edge,
            child_ordinal,
        ))
    );

    let attestation = holder
        .registry_for_test()
        .attest_ready_recovered_lifecycle_sign(&coordinator, child_ordinal)
        .expect("typed live Commit Sign is the sole Ready bounded-I/O carrier");
    assert_eq!(
        attestation.demand(),
        ReadyRecoveredLifecycleSignDemandV1::BoundedIo
    );
    let child_record = coordinator.records[&child_ordinal].clone();
    let sign_lease = TurnLease {
        id: LeaseId(lease.id().0 + 1),
        ordinal: child_ordinal,
        owner: child_record.owner,
        key: child_record.key,
        work_class: child_record.work_class,
        stage: child_record.stage,
        rank: super::super::SchedulerRank::new(0, 0, 0, 0, 0, 0, 0, 0),
        physical_slots: child_record.physical_slots.clone(),
        output_reservation: Some(super::super::schema::LeaseCapacityReservation::new(
            CapacityClass::Consensus,
            0,
        )),
    };
    coordinator.ready_index.remove(&child_ordinal);
    coordinator
        .records
        .get_mut(&child_ordinal)
        .expect("live Commit Sign row remains installed")
        .state = LifecycleState::Claimed(sign_lease.id());
    coordinator.active_lease = Some(sign_lease.clone());

    let continuation = coordinator.durable_records[&lease.ordinal()].continuation;
    coordinator
        .durable_records
        .get_mut(&lease.ordinal())
        .expect("live Validate predecessor metadata remains installed")
        .continuation = super::super::schema::DurableContinuation::None;
    assert!(matches!(
        holder
            .registry_for_test_mut()
            .prepare_recovered_lifecycle_sign_dispatch(&coordinator, &sign_lease),
        Err(RecoveredLifecycleSignDispatchProjectionErrorV1::InvalidCarrier)
    ));
    coordinator
        .durable_records
        .get_mut(&lease.ordinal())
        .expect("live Validate predecessor metadata remains installed")
        .continuation = continuation;

    let prepared = holder
        .registry_for_test_mut()
        .prepare_recovered_lifecycle_sign_dispatch(&coordinator, &sign_lease)
        .expect("project the exact claimed live Commit Sign once");
    let dispatch_key = prepared.dispatch_key();
    let task = prepared.commit_for_worker();
    assert_eq!(task.dispatch_key(), dispatch_key);
    assert!(matches!(
        holder
            .registry_for_test_mut()
            .prepare_recovered_lifecycle_sign_dispatch(&coordinator, &sign_lease),
        Err(RecoveredLifecycleSignDispatchProjectionErrorV1::AlreadyDispatched)
    ));

    if sign_phase == wire::GlobalPhase::Prepare {
        let AdapterEffect::Sign {
            tag: sign_tag,
            request,
        } = child_sign_effect
        else {
            unreachable!("validated receiver successor remains one Vote Sign")
        };
        let SignRequest::Vote(local_vote) = &request else {
            unreachable!("validated receiver successor remains one Prepare Vote Sign")
        };
        let roster_len = u32::try_from(fixture.verified.context().roster.len())
            .expect("fixture roster length fits a validator index");
        let mut peer_vote = local_vote.clone();
        peer_vote.signer = local_vote
            .signer
            .checked_add(1)
            .expect("fixture signer advances")
            % roster_len;
        peer_vote.signature = vec![marker.wrapping_add(1); 96];
        let peer_message =
            wire::ConsensusMessageV2::new(wire::ConsensusMessageV2Payload::Vote(peer_vote));
        let deferred = adapter
            .receive_authenticated(AuthenticatedConsensusMessage::for_test(
                peer_message.clone(),
            ))
            .expect("admit one authenticated peer Prepare behind the receiver Sign fence");
        assert_eq!(
            deferred.disposition(),
            reducer::StepDisposition::Ignored(reducer::IgnoreReason::Busy)
        );

        let queue_projection = |adapter: &mut SumeragiV2Adapter| {
            adapter
                .status()
                .expect("snapshot receiver deferred queues")
                .liveness
                .queues
                .into_iter()
                .filter(|status| {
                    matches!(
                        status.queue,
                        wire::SumeragiV2QueueKind::DeferredCompletion
                            | wire::SumeragiV2QueueKind::DeferredProgress
                            | wire::SumeragiV2QueueKind::DeferredNormal
                    )
                })
                .map(|status| {
                    (
                        status.queue,
                        status.depth,
                        status.capacity,
                        status.service_debt,
                    )
                })
                .collect::<Vec<_>>()
        };
        let queue_projection_before = queue_projection(&mut adapter);
        assert_eq!(
            queue_projection_before
                .iter()
                .find(|(queue, ..)| *queue == wire::SumeragiV2QueueKind::DeferredCompletion)
                .map(|(_, depth, ..)| *depth),
            Some(0)
        );
        assert_eq!(
            queue_projection_before
                .iter()
                .find(|(queue, ..)| *queue == wire::SumeragiV2QueueKind::DeferredProgress)
                .map(|(_, depth, ..)| *depth),
            Some(0)
        );
        assert_eq!(
            queue_projection_before
                .iter()
                .find(|(queue, ..)| *queue == wire::SumeragiV2QueueKind::DeferredNormal)
                .map(|(_, depth, ..)| *depth),
            Some(1)
        );
        let ordinals_before = adapter.all_deferred_admission_ordinals();
        let authenticated_before = adapter.authenticated_deferred_admission_ordinals();
        let (owned_tag, deferred_ordinal) = adapter
            .deferred_authenticated_message_owner(&peer_message)
            .expect("the exact authenticated peer Prepare retains one deferred owner");
        assert_eq!(owned_tag, sign_tag);
        let ownership_before = adapter
            .deferred_occurrence_ownership(deferred_ordinal)
            .expect("the deferred peer Prepare retains its opaque occurrence authority");
        assert!(ownership_before.is_authenticated_ingress());
        assert!(ownership_before.still_retained());

        let keys = durable_store_keys(marker);
        let signer =
            usize::try_from(local_vote.signer).expect("fixture local Vote signer is representable");
        let signature = iroha_crypto::Signature::try_new(
            keys[signer].private_key(),
            &request.signature_preimage(),
        )
        .expect("sign exact receiver Prepare Vote task");
        let signature = signature.payload().to_vec();
        let authority = crate::sumeragi::v2_worker::RecoveredLifecycleSignAdapterCompletionAuthorityV1::for_test(
            child_ordinal,
            sign_tag,
            request,
            signature.clone(),
            None,
            RecoveredLifecycleSignClassV1::PhaseVote,
        );
        let preview = adapter
            .prepare_recovered_lifecycle_sign_completion(authority)
            .expect("preview receiver Prepare signature ahead of Busy-deferred peer ingress");
        assert_eq!(
            preview.settlement_family(),
            Some(crate::sumeragi::v2::RecoveredLifecycleSignAdapterSettlementFamilyV1::Broadcast)
        );
        drop(preview);

        assert_eq!(queue_projection(&mut adapter), queue_projection_before);
        assert_eq!(adapter.all_deferred_admission_ordinals(), ordinals_before);
        assert_eq!(
            adapter.authenticated_deferred_admission_ordinals(),
            authenticated_before
        );
        assert_eq!(
            adapter.deferred_authenticated_message_owner(&peer_message),
            Some((owned_tag, deferred_ordinal))
        );
        let ownership_after = adapter
            .deferred_occurrence_ownership(deferred_ordinal)
            .expect("drop retains the exact authenticated peer Prepare owner");
        assert_eq!(ownership_after, ownership_before);
        assert!(ownership_after.still_retained());
        assert!(adapter.signature_fence_is_active());

        let signed = adapter
            .signature_completed(sign_tag, signature)
            .expect("apply the same exact receiver Prepare signature after inert preview drop");
        assert!(matches!(
            signed.effects(),
            [AdapterEffect::Broadcast(wire::ConsensusMessageV2 {
                payload: wire::ConsensusMessageV2Payload::Vote(_),
                ..
            })]
        ));
        let (_effects, evidence) = adapter
            .drain_deferred_with_evidence()
            .expect("service receiver peer Prepare after its Sign fence opens")
            .expect("the exact Busy-deferred peer Prepare remains selectable");
        assert!(evidence.validate_exact());
        assert_eq!(evidence.admission_ordinal, deferred_ordinal);
        assert_eq!(
            evidence.priority,
            crate::sumeragi::v2::DeferredPriority::Normal
        );
        assert_eq!(
            evidence.service_cursor_before,
            crate::sumeragi::v2::DeferredPriority::Completion
        );
        assert_eq!(
            evidence.service_cursor_after,
            crate::sumeragi::v2::DeferredPriority::Completion
        );
        assert_eq!(evidence.queue_lengths_before.completion, 0);
        assert_eq!(evidence.queue_lengths_before.progress, 0);
        assert_eq!(evidence.queue_lengths_before.normal, 1);
    }
}

#[cfg(feature = "bls")]
#[test]
fn ready_validate_commit_sign_publishes_one_atomic_live_transaction() {
    assert_ready_validate_vote_sign_live_transaction(true, wire::GlobalPhase::Commit);
}

#[cfg(feature = "bls")]
#[test]
fn ready_validate_prepare_sign_uses_typed_dispatch_and_exact_predecessor() {
    assert_ready_validate_vote_sign_live_transaction(true, wire::GlobalPhase::Prepare);
}

#[cfg(feature = "bls")]
#[test]
fn ready_validate_commit_sign_rejects_missing_ledger_store_and_fails_closed() {
    assert_ready_validate_vote_sign_live_transaction(false, wire::GlobalPhase::Commit);
}

#[cfg(feature = "bls")]
#[test]
fn recovered_wal_validate_cut_detaches_only_validated_completion_and_restores_on_drop() {
    {
        let ReadyDurableValidateFixture {
            fixture,
            _directory,
            mut holder,
            lease,
            durable: _,
        } = ready_durable_validate_fixture(0xDC, ReadyDurableValidateFixtureOutcome::Validated);
        let before = format!("{:?}", holder.registry_for_test());
        let prepared = holder
            .registry_for_test_mut()
            .prepare_ready_durable_validate_execution(&lease, fixture.slot, &fixture.verified)
            .expect("prepare exact validated recovered-WAL parent");
        let cut = match prepared.into_recovered_wal_validate_registry_cut() {
            Ok(cut) => cut,
            Err(_prepared) => panic!("validated completion must detach into WAL parent cut"),
        };
        assert!(cut.detached_work_is_exact_for_test());
        drop(cut);
        assert_eq!(format!("{:?}", holder.registry_for_test()), before);
    }

    {
        let ReadyDurableValidateFixture {
            fixture,
            _directory,
            mut holder,
            lease,
            durable: _,
        } = ready_durable_validate_fixture(0xDD, ReadyDurableValidateFixtureOutcome::Rejected);
        let before = format!("{:?}", holder.registry_for_test());
        let prepared = holder
            .registry_for_test_mut()
            .prepare_ready_durable_validate_execution(&lease, fixture.slot, &fixture.verified)
            .expect("prepare exact rejected recovered-WAL parent candidate");
        let prepared = match prepared.into_recovered_wal_validate_registry_cut() {
            Ok(_cut) => panic!("rejected completion cannot become a WAL vote parent"),
            Err(prepared) => prepared,
        };
        drop(prepared);
        assert_eq!(format!("{:?}", holder.registry_for_test()), before);
    }
}

#[cfg(feature = "bls")]
#[test]
#[allow(clippy::too_many_lines)]
fn ready_validate_execution_preflight_rejects_foreign_or_malformed_authority() {
    {
        let ReadyDurableValidateFixture {
            fixture,
            _directory,
            mut holder,
            mut lease,
            durable: _,
        } = ready_durable_validate_fixture(0xD2, ReadyDurableValidateFixtureOutcome::Validated);
        lease.owner = OwnerId::new(
            super::super::CausalRoot::new(LifecycleDigest::new([0xD2; 32])),
            lease.owner.first_admission_ordinal(),
        );
        assert!(matches!(
            holder
                .registry_for_test_mut()
                .prepare_ready_durable_validate_execution(&lease, fixture.slot, &fixture.verified,),
            Err(ReadyDurableValidateExecutionError::Registry(
                RegistryError::Missing
            ))
        ));
    }

    {
        let ReadyDurableValidateFixture {
            fixture,
            _directory,
            mut holder,
            mut lease,
            durable: _,
        } = ready_durable_validate_fixture(0xD3, ReadyDurableValidateFixtureOutcome::Validated);
        lease
            .physical_slots
            .insert(fixture.slot, LifecycleDigest::new([0xD3; 32]));
        assert!(matches!(
            holder
                .registry_for_test_mut()
                .prepare_ready_durable_validate_execution(&lease, fixture.slot, &fixture.verified,),
            Err(ReadyDurableValidateExecutionError::Registry(
                RegistryError::DigestMismatch
            ))
        ));
    }

    {
        let ReadyDurableValidateFixture {
            fixture,
            _directory,
            mut holder,
            mut lease,
            durable: _,
        } = ready_durable_validate_fixture(0xD4, ReadyDurableValidateFixtureOutcome::Rejected);
        lease.stage = super::super::LifecycleStage::new(
            super::super::LifecycleStageKind::StoreBody,
            super::super::PredecessorScope::Independent,
        );
        assert!(matches!(
            holder
                .registry_for_test_mut()
                .prepare_ready_durable_validate_execution(&lease, fixture.slot, &fixture.verified,),
            Err(ReadyDurableValidateExecutionError::InvalidLeaseShape)
        ));
    }

    {
        let (mut fixture, _directory, _store, _durable) = durable_validate_store_fixture(0xD5);
        assert!(matches!(
            fixture.registry.prepare_ready_durable_validate_execution(
                &fixture.lease,
                fixture.slot,
                &fixture.verified,
            ),
            Err(ReadyDurableValidateExecutionError::WrongWorkKind)
        ));
    }

    {
        let mut exact =
            ready_durable_validate_fixture(0xD6, ReadyDurableValidateFixtureOutcome::Validated);
        let WaitingDurableValidateFixture {
            fixture: deferred_fixture,
            _directory: deferred_directory,
            mut store,
            durable,
            coordinator: _,
            holder: _,
            dispatch,
        } = waiting_durable_validate_fixture(0xD7);
        let reference = detached_validation_merge_reference(&durable);
        let deferred = dispatch
            .execute(&mut store, |_| {
                Err::<wire::ExecutionCommitment, _>(DetachedValidationError::MissingMergeSidecar(
                    reference,
                ))
            })
            .expect("execute foreign deferred outcome");
        let ExecutedDurableValidateDispatch {
            executed: ExecutedDurableValidateExecution { outcome, .. },
            ..
        } = deferred;
        let work = exact
            .holder
            .registry_for_test_mut()
            .entries
            .get_mut(&exact.fixture.address)
            .expect("exact fixture retains Ready carrier");
        let ConcreteLifecycleWorkKind::DurableValidateCompletion(completion) = &mut work.kind
        else {
            unreachable!("exact fixture retains Ready completion")
        };
        completion.outcome = outcome;
        let _keep_foreign_files = deferred_directory;
        assert_ne!(deferred_fixture.address, exact.fixture.address);
        assert!(matches!(
            exact
                .holder
                .registry_for_test_mut()
                .prepare_ready_durable_validate_execution(
                    &exact.lease,
                    exact.fixture.slot,
                    &exact.fixture.verified,
                ),
            Err(ReadyDurableValidateExecutionError::Registry(
                RegistryError::CorruptWork
            ))
        ));
    }

    {
        let mut first =
            ready_durable_validate_fixture(0xD8, ReadyDurableValidateFixtureOutcome::Validated);
        let mut foreign =
            ready_durable_validate_fixture(0xD9, ReadyDurableValidateFixtureOutcome::Rejected);
        let first_work = first
            .holder
            .registry_for_test_mut()
            .entries
            .get_mut(&first.fixture.address)
            .expect("first fixture retains Ready carrier");
        let foreign_work = foreign
            .holder
            .registry_for_test_mut()
            .entries
            .get_mut(&foreign.fixture.address)
            .expect("foreign fixture retains Ready carrier");
        let ConcreteLifecycleWorkKind::DurableValidateCompletion(first_completion) =
            &mut first_work.kind
        else {
            unreachable!("first fixture retains Ready completion")
        };
        let ConcreteLifecycleWorkKind::DurableValidateCompletion(foreign_completion) =
            &mut foreign_work.kind
        else {
            unreachable!("foreign fixture retains Ready completion")
        };
        core::mem::swap(
            &mut first_completion.outcome,
            &mut foreign_completion.outcome,
        );
        assert!(matches!(
            first
                .holder
                .registry_for_test_mut()
                .prepare_ready_durable_validate_execution(
                    &first.lease,
                    first.fixture.slot,
                    &first.fixture.verified,
                ),
            Err(ReadyDurableValidateExecutionError::Registry(
                RegistryError::CorruptWork
            ))
        ));
    }

    {
        let mut exact =
            ready_durable_validate_fixture(0xDE, ReadyDurableValidateFixtureOutcome::Rejected);
        let foreign = durable_validate_fixture(0xDF);
        let before = format!("{:?}", exact.holder.registry_for_test());
        assert!(matches!(
            exact
                .holder
                .registry_for_test_mut()
                .prepare_ready_durable_validate_execution(
                    &exact.lease,
                    exact.fixture.slot,
                    &foreign.verified,
                ),
            Err(ReadyDurableValidateExecutionError::Projection(_))
        ));
        assert_eq!(format!("{:?}", exact.holder.registry_for_test()), before);
    }
}

#[cfg(feature = "bls")]
#[test]
fn rejected_completion_digest_ignores_diagnostic_display_text() {
    let first = waiting_durable_validate_fixture(0xCE);
    let second = waiting_durable_validate_fixture(0xCE);
    let WaitingDurableValidateFixture {
        fixture: first_fixture,
        _directory: first_directory,
        store: mut first_store,
        durable: first_durable,
        coordinator: _first_coordinator,
        holder: _first_holder,
        dispatch: first_dispatch,
    } = first;
    let WaitingDurableValidateFixture {
        fixture: second_fixture,
        _directory: second_directory,
        store: mut second_store,
        durable: second_durable,
        coordinator: _second_coordinator,
        holder: _second_holder,
        dispatch: second_dispatch,
    } = second;
    assert_eq!(first_fixture.address, second_fixture.address);
    assert_eq!(first_durable, second_durable);
    let first_executed = first_dispatch
        .execute(&mut first_store, |_| {
            Err::<wire::ExecutionCommitment, _>(DetachedValidationError::Invalid(
                "diagnostic wording alpha",
            ))
        })
        .expect("execute first deterministic rejection");
    let second_executed = second_dispatch
        .execute(&mut second_store, |_| {
            Err::<wire::ExecutionCommitment, _>(DetachedValidationError::Invalid(
                "diagnostic wording beta",
            ))
        })
        .expect("execute second deterministic rejection");
    assert_ne!(
        first_executed.outcome().rejection_reason(),
        second_executed.outcome().rejection_reason()
    );
    assert_eq!(
        first_executed.outcome().rejection_identity(),
        Some(&BodyValidationRejectionIdentity::Rejected)
    );
    assert_eq!(
        first_executed.outcome().rejection_identity(),
        second_executed.outcome().rejection_identity()
    );
    let incumbent_digest = first_fixture.lease.physical_slots()[&first_fixture.slot];
    let first_digest = durable_validate_completion_digest(
        incumbent_digest,
        first_fixture.expected_manifest_hash,
        first_executed.outcome(),
    )
    .expect("first rejection derives one replacement digest");
    let second_digest = durable_validate_completion_digest(
        incumbent_digest,
        second_fixture.expected_manifest_hash,
        second_executed.outcome(),
    )
    .expect("second rejection derives one replacement digest");
    assert_ne!(first_digest, incumbent_digest);
    assert_eq!(first_digest, second_digest);
    drop(first_directory);
    drop(second_directory);
}

#[cfg(feature = "bls")]
#[test]
fn merge_sidecar_deferral_retains_dispatch_and_leaves_waiting_row_original() {
    let WaitingDurableValidateFixture {
        fixture,
        _directory,
        mut store,
        durable,
        mut coordinator,
        mut holder,
        dispatch,
    } = waiting_durable_validate_fixture(0xC2);
    let reference = detached_validation_merge_reference(&durable);
    let wait = dispatch.wait_token_for_test();
    let coordinator_before = format!("{coordinator:?}");
    let registry_before = format!("{:?}", holder.registry_for_test());
    let old_digest = fixture.lease.physical_slots()[&fixture.slot];
    let executed = dispatch
        .execute(&mut store, |_| {
            Err::<wire::ExecutionCommitment, _>(DetachedValidationError::MissingMergeSidecar(
                reference.clone(),
            ))
        })
        .expect("execute exact deferred Validate dispatch");

    let publication = coordinator
        .complete_durable_validate_dispatch(&mut holder, executed)
        .expect("retain exact merge-sidecar deferral");
    let DurableValidateCompletionPublication::DeferredMergeSidecar(deferred) = publication else {
        panic!("missing merge sidecar must not publish an executable carrier")
    };
    assert_eq!(deferred.missing_reference(), &reference);
    assert_eq!(deferred.dispatch_for_test().wait_token_for_test(), wait);
    assert_eq!(
        deferred.dispatch_for_test().outcome().durable_body(),
        &durable
    );
    assert_eq!(format!("{coordinator:?}"), coordinator_before);
    assert_eq!(format!("{:?}", holder.registry_for_test()), registry_before);
    assert_eq!(
        coordinator.records[&fixture.lease.ordinal()].state,
        LifecycleState::Waiting(wait)
    );
    assert_eq!(
        coordinator.records[&fixture.lease.ordinal()].physical_slots[&fixture.slot],
        old_digest
    );
    assert!(!coordinator.ready_index.contains(&fixture.lease.ordinal()));
    assert!(matches!(
        holder.registry_for_test().entries[&fixture.address].kind,
        ConcreteLifecycleWorkKind::DurableValidateBody(_)
    ));
}

#[cfg(feature = "bls")]
#[test]
#[allow(clippy::too_many_lines)]
fn validate_completion_precommit_failures_preserve_both_sides_and_dispatch() {
    {
        let WaitingDurableValidateFixture {
            fixture,
            _directory,
            mut store,
            durable,
            mut coordinator,
            mut holder,
            dispatch,
        } = waiting_durable_validate_fixture(0xC3);
        let commitment = ValidatedBodyReceipt::for_test(durable.clone()).execution_commitment();
        let mut executed = dispatch
            .execute(&mut store, |_| Ok::<_, DetachedValidationError>(commitment))
            .expect("execute stale-digest completion fixture");
        executed.executed.request.incumbent_digest = LifecycleDigest::new([0xC3; 32]);
        let coordinator_before = format!("{coordinator:?}");
        let registry_before = format!("{:?}", holder.registry_for_test());
        let dispatch_before = format!("{executed:?}");

        let Err((error, returned)) =
            coordinator.complete_durable_validate_dispatch(&mut holder, executed)
        else {
            panic!("stale incumbent digest must fail before publication")
        };
        assert_eq!(
            error,
            DurableValidateCompletionPublicationError::Registry(
                DurableValidateCompletionConversionError::Execution(
                    DurableValidateExecutionError::Registry(RegistryError::DigestMismatch)
                )
            )
        );
        assert_eq!(format!("{returned:?}"), dispatch_before);
        assert_eq!(format!("{coordinator:?}"), coordinator_before);
        assert_eq!(format!("{:?}", holder.registry_for_test()), registry_before);
        assert_eq!(returned.outcome().durable_body(), &durable);
        assert_eq!(returned.executed.request.address, fixture.address);
    }

    {
        let WaitingDurableValidateFixture {
            fixture: _,
            _directory,
            mut store,
            durable,
            mut coordinator,
            mut holder,
            dispatch,
        } = waiting_durable_validate_fixture(0xC4);
        let commitment = ValidatedBodyReceipt::for_test(durable.clone()).execution_commitment();
        let mut executed = dispatch
            .execute(&mut store, |_| Ok::<_, DetachedValidationError>(commitment))
            .expect("execute stale-address completion fixture");
        executed.executed.request.address.slot = PhysicalSlotId::for_capacity(
            CapacityClass::Effect,
            executed.executed.request.address.slot.1.saturating_add(1),
        );
        let coordinator_before = format!("{coordinator:?}");
        let registry_before = format!("{:?}", holder.registry_for_test());
        let dispatch_before = format!("{executed:?}");

        let Err((_, returned)) =
            coordinator.complete_durable_validate_dispatch(&mut holder, executed)
        else {
            panic!("foreign Validate address must fail before publication")
        };
        assert_eq!(format!("{returned:?}"), dispatch_before);
        assert_eq!(format!("{coordinator:?}"), coordinator_before);
        assert_eq!(format!("{:?}", holder.registry_for_test()), registry_before);
        assert_eq!(returned.outcome().durable_body(), &durable);
    }

    {
        let WaitingDurableValidateFixture {
            fixture,
            _directory,
            mut store,
            durable,
            mut coordinator,
            mut holder,
            dispatch,
        } = waiting_durable_validate_fixture(0xC5);
        let commitment = ValidatedBodyReceipt::for_test(durable.clone()).execution_commitment();
        let executed = dispatch
            .execute(&mut store, |_| Ok::<_, DetachedValidationError>(commitment))
            .expect("execute wrong-carrier completion fixture");
        let incumbent = holder
            .registry_for_test_mut()
            .entries
            .remove(&fixture.address)
            .expect("wrong-carrier fixture removes exact Validate incumbent");
        let ConcreteLifecycleWorkKind::DurableValidateBody(validate) = incumbent.kind else {
            unreachable!("wrong-carrier fixture starts with durable Validate")
        };
        let pending =
            ConcreteLifecycleWork::from_inert_fixture_for_test(validate.effect, validate.pending)
                .expect("rebuild pending Validate wrong carrier");
        assert!(
            holder
                .registry_for_test_mut()
                .entries
                .insert(fixture.address, pending)
                .is_none()
        );
        let coordinator_before = format!("{coordinator:?}");
        let registry_before = format!("{:?}", holder.registry_for_test());
        let dispatch_before = format!("{executed:?}");

        let Err((error, returned)) =
            coordinator.complete_durable_validate_dispatch(&mut holder, executed)
        else {
            panic!("wrong concrete carrier must fail before publication")
        };
        assert_eq!(
            error,
            DurableValidateCompletionPublicationError::Registry(
                DurableValidateCompletionConversionError::Execution(
                    DurableValidateExecutionError::WrongWorkKind
                )
            )
        );
        assert_eq!(format!("{returned:?}"), dispatch_before);
        assert_eq!(format!("{coordinator:?}"), coordinator_before);
        assert_eq!(format!("{:?}", holder.registry_for_test()), registry_before);
    }

    {
        let WaitingDurableValidateFixture {
            fixture,
            _directory,
            mut store,
            durable,
            mut coordinator,
            mut holder,
            dispatch,
        } = waiting_durable_validate_fixture(0xC6);
        let commitment = ValidatedBodyReceipt::for_test(durable.clone()).execution_commitment();
        let executed = dispatch
            .execute(&mut store, |_| Ok::<_, DetachedValidationError>(commitment))
            .expect("execute key-mutation completion fixture");
        let old_key = fixture.lease.key();
        let foreign_subject = LifecycleDigest::new([0xC6; 32]);
        let foreign_key = super::super::LifecycleKey::new(
            old_key.context(),
            old_key.round(),
            old_key.proposal_round(),
            Some(foreign_subject),
            LifecyclePhase::Validate,
            old_key.execution_commitment(),
        );
        assert_ne!(foreign_key, old_key);
        assert_eq!(
            coordinator.key_index.remove(&old_key),
            Some(fixture.lease.ordinal())
        );
        coordinator
            .records
            .get_mut(&fixture.lease.ordinal())
            .expect("key-mutation fixture retains target record")
            .key = foreign_key;
        assert!(
            coordinator
                .key_index
                .insert(foreign_key, fixture.lease.ordinal())
                .is_none()
        );
        let coordinator_before = format!("{coordinator:?}");
        let registry_before = format!("{:?}", holder.registry_for_test());
        let dispatch_before = format!("{executed:?}");

        let Err((error, returned)) =
            coordinator.complete_durable_validate_dispatch(&mut holder, executed)
        else {
            panic!("consistent key/index mutation must fail exact async authority")
        };
        assert_eq!(
            error,
            DurableValidateCompletionPublicationError::InvalidWaitingState
        );
        assert_eq!(format!("{returned:?}"), dispatch_before);
        assert_eq!(format!("{coordinator:?}"), coordinator_before);
        assert_eq!(format!("{:?}", holder.registry_for_test()), registry_before);
    }

    {
        let WaitingDurableValidateFixture {
            fixture,
            _directory,
            mut store,
            durable,
            mut coordinator,
            mut holder,
            dispatch,
        } = waiting_durable_validate_fixture(0xC7);
        let commitment = ValidatedBodyReceipt::for_test(durable.clone()).execution_commitment();
        let executed = dispatch
            .execute(&mut store, |_| Ok::<_, DetachedValidationError>(commitment))
            .expect("execute corrupt-episode completion fixture");
        coordinator
            .records
            .get_mut(&fixture.lease.ordinal())
            .expect("episode corruption fixture retains target record")
            .episode
            .frozen_predecessors
            .insert(fixture.lease.ordinal() + 1000);
        let coordinator_before = format!("{coordinator:?}");
        let registry_before = format!("{:?}", holder.registry_for_test());
        let dispatch_before = format!("{executed:?}");

        let Err((error, returned)) =
            coordinator.complete_durable_validate_dispatch(&mut holder, executed)
        else {
            panic!("corrupt independent episode must fail before publication")
        };
        assert_eq!(
            error,
            DurableValidateCompletionPublicationError::InvalidWaitingState
        );
        assert_eq!(format!("{returned:?}"), dispatch_before);
        assert_eq!(format!("{coordinator:?}"), coordinator_before);
        assert_eq!(format!("{:?}", holder.registry_for_test()), registry_before);
    }
}

#[cfg(feature = "bls")]
#[test]
fn validate_completion_rejects_reverse_index_and_duplicate_record_key_intact() {
    {
        let WaitingDurableValidateFixture {
            fixture,
            _directory,
            mut store,
            durable,
            mut coordinator,
            mut holder,
            dispatch,
        } = waiting_durable_validate_fixture(0xCA);
        let commitment = ValidatedBodyReceipt::for_test(durable.clone()).execution_commitment();
        let executed = dispatch
            .execute(&mut store, |_| Ok::<_, DetachedValidationError>(commitment))
            .expect("execute reverse-index completion fixture");
        let key = fixture.lease.key();
        let alias_key = super::super::LifecycleKey::new(
            key.context(),
            key.round(),
            key.proposal_round(),
            key.subject(),
            LifecyclePhase::Apply,
            key.execution_commitment(),
        );
        assert_ne!(alias_key, key);
        assert!(
            coordinator
                .key_index
                .insert(alias_key, fixture.lease.ordinal())
                .is_none()
        );
        let coordinator_before = format!("{coordinator:?}");
        let registry_before = format!("{:?}", holder.registry_for_test());
        let dispatch_before = format!("{executed:?}");

        let Err((error, returned)) =
            coordinator.complete_durable_validate_dispatch(&mut holder, executed)
        else {
            panic!("reverse key-index alias must fail completion preflight")
        };
        assert_eq!(
            error,
            DurableValidateCompletionPublicationError::InvalidWaitingState
        );
        assert_eq!(format!("{returned:?}"), dispatch_before);
        assert_eq!(format!("{coordinator:?}"), coordinator_before);
        assert_eq!(format!("{:?}", holder.registry_for_test()), registry_before);
    }

    {
        let WaitingDurableValidateFixture {
            fixture,
            _directory,
            mut store,
            durable,
            mut coordinator,
            mut holder,
            dispatch,
        } = waiting_durable_validate_fixture(0xCB);
        let commitment = ValidatedBodyReceipt::for_test(durable.clone()).execution_commitment();
        let executed = dispatch
            .execute(&mut store, |_| Ok::<_, DetachedValidationError>(commitment))
            .expect("execute duplicate-key completion fixture");
        let alias_ordinal = fixture.lease.ordinal() + 1000;
        let mut alias = coordinator.records[&fixture.lease.ordinal()].clone();
        alias.ordinal = alias_ordinal;
        alias.state = LifecycleState::Ready;
        assert!(coordinator.records.insert(alias_ordinal, alias).is_none());
        let coordinator_before = format!("{coordinator:?}");
        let registry_before = format!("{:?}", holder.registry_for_test());
        let dispatch_before = format!("{executed:?}");

        let Err((error, returned)) =
            coordinator.complete_durable_validate_dispatch(&mut holder, executed)
        else {
            panic!("duplicate lifecycle record key must fail completion preflight")
        };
        assert_eq!(
            error,
            DurableValidateCompletionPublicationError::InvalidWaitingState
        );
        assert_eq!(format!("{returned:?}"), dispatch_before);
        assert_eq!(format!("{coordinator:?}"), coordinator_before);
        assert_eq!(format!("{:?}", holder.registry_for_test()), registry_before);
    }
}

#[cfg(feature = "bls")]
#[test]
fn validate_completion_guard_restores_incumbent_on_unwind_before_swap() {
    let WaitingDurableValidateFixture {
        fixture: _,
        _directory,
        mut store,
        durable,
        coordinator,
        mut holder,
        dispatch,
    } = waiting_durable_validate_fixture(0xC8);
    let commitment = ValidatedBodyReceipt::for_test(durable).execution_commitment();
    let executed = dispatch
        .execute(&mut store, |_| Ok::<_, DetachedValidationError>(commitment))
        .expect("execute unwind completion fixture");
    let coordinator_before = format!("{coordinator:?}");
    let registry_before = format!("{:?}", holder.registry_for_test());
    let prepared = holder
        .registry_for_test_mut()
        .prepare_executed_durable_validate_completion(executed)
        .expect("reattach unwind completion fixture");

    let unwind = catch_unwind(AssertUnwindSafe(move || {
        let _staged = prepared
            .stage_executable_carrier()
            .expect("stage unwind-safe Validate carrier");
        panic!("test-only panic before coordinator swap");
    }));
    assert!(unwind.is_err());
    assert_eq!(format!("{coordinator:?}"), coordinator_before);
    assert_eq!(format!("{:?}", holder.registry_for_test()), registry_before);
}

#[cfg(feature = "bls")]
#[test]
fn duplicate_old_digest_completion_cas_returns_exact_dispatch_intact() {
    let first = waiting_durable_validate_fixture(0xC9);
    let second = waiting_durable_validate_fixture(0xC9);
    let WaitingDurableValidateFixture {
        fixture: first_fixture,
        _directory: first_directory,
        store: mut first_store,
        durable: first_durable,
        coordinator: mut first_coordinator,
        holder: mut first_holder,
        dispatch: first_dispatch,
    } = first;
    let WaitingDurableValidateFixture {
        fixture: second_fixture,
        _directory: second_directory,
        store: mut second_store,
        durable: second_durable,
        coordinator: _second_coordinator,
        holder: _second_holder,
        dispatch: second_dispatch,
    } = second;
    assert_eq!(first_fixture.address, second_fixture.address);
    assert_eq!(first_durable, second_durable);
    let first_commitment =
        ValidatedBodyReceipt::for_test(first_durable.clone()).execution_commitment();
    let second_commitment = ValidatedBodyReceipt::for_test(second_durable).execution_commitment();
    let first_executed = first_dispatch
        .execute(&mut first_store, |_| {
            Ok::<_, DetachedValidationError>(first_commitment)
        })
        .expect("execute first duplicate-CAS fixture");
    let second_executed = second_dispatch
        .execute(&mut second_store, |_| {
            Ok::<_, DetachedValidationError>(second_commitment)
        })
        .expect("execute second duplicate-CAS fixture");
    let mut waiting_again = first_coordinator.clone();
    let _publication = first_coordinator
        .complete_durable_validate_dispatch(&mut first_holder, first_executed)
        .expect("publish first exact completion carrier");
    let coordinator_before = format!("{waiting_again:?}");
    let registry_before = format!("{:?}", first_holder.registry_for_test());
    let dispatch_before = format!("{second_executed:?}");

    let Err((error, returned)) =
        waiting_again.complete_durable_validate_dispatch(&mut first_holder, second_executed)
    else {
        panic!("old-digest completion must not replace an installed completion")
    };
    assert!(matches!(
        error,
        DurableValidateCompletionPublicationError::Registry(
            DurableValidateCompletionConversionError::Execution(
                DurableValidateExecutionError::Registry(RegistryError::DigestMismatch)
                    | DurableValidateExecutionError::WrongWorkKind
            )
        )
    ));
    assert_eq!(format!("{returned:?}"), dispatch_before);
    assert_eq!(format!("{waiting_again:?}"), coordinator_before);
    assert_eq!(
        format!("{:?}", first_holder.registry_for_test()),
        registry_before
    );
    drop(first_directory);
    drop(second_directory);
}

#[cfg(feature = "bls")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reset16FreshH1ValidateApplyDrift {
    None,
    BodyFrame,
    CommitQc,
}

#[cfg(feature = "bls")]
#[test]
fn reset16_fresh_h1_live_and_recovered_dispatch_contexts_are_closed() {
    let fixture = crate::sumeragi::v2_apply::production_recovered_decision_apply_fixture_v1();
    let context = fixture.verified.context();
    let lifecycle_context = super::super::projection::lifecycle_context(context);
    let owner = OwnerId::new(CausalRoot::new(LifecycleDigest::new([0x91; 32])), 7);
    let address = ConcreteWorkAddress::new(
        owner,
        7,
        PhysicalSlotId::for_capacity(CapacityClass::Effect, 0),
    )
    .expect("construct exact fresh-H1 Apply address");
    let digest = LifecycleDigest::new([0x92; 32]);
    let live = LifecycleDecisionApplyDispatchIdentityV1::new(
        lifecycle_context,
        address,
        digest,
        LifecycleDecisionApplyLineageV1::Live,
    );
    let recovered = LifecycleDecisionApplyDispatchIdentityV1::new(
        lifecycle_context,
        address,
        digest,
        LifecycleDecisionApplyLineageV1::Recovered,
    );
    assert!(live.matches_height_context(context));
    assert!(recovered.matches_height_context(context));
    assert!(live.matches_carrier(
        lifecycle_context,
        address,
        digest,
        LifecycleDecisionApplyLineageV1::Live,
    ));
    assert!(!live.matches_carrier(
        lifecycle_context,
        address,
        digest,
        LifecycleDecisionApplyLineageV1::Recovered,
    ));
    assert!(recovered.matches_carrier(
        lifecycle_context,
        address,
        digest,
        LifecycleDecisionApplyLineageV1::Recovered,
    ));
    assert!(!recovered.matches_carrier(
        lifecycle_context,
        address,
        digest,
        LifecycleDecisionApplyLineageV1::Live,
    ));

    let mut foreign_context = context.clone();
    foreign_context.leader_seed[0] ^= 0xFF;
    assert_ne!(foreign_context.id(), context.id());
    assert!(!live.matches_height_context(&foreign_context));
    assert!(!recovered.matches_height_context(&foreign_context));

    let mut foreign_height = context.clone();
    foreign_height.height = foreign_height
        .height
        .checked_add(1)
        .expect("fresh-H1 height has one successor");
    assert!(!live.matches_height_context(&foreign_height));
    assert!(!recovered.matches_height_context(&foreign_height));
}

#[cfg(feature = "bls")]
#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
fn install_reset16_certified_store_for_launch(
    registry: &mut LifecycleWorkRegistryHolder,
    verified: &VerifiedHeightContext,
    fetch_effect: AdapterEffect,
    store_effect: AdapterEffect,
    authenticated_response: &crate::sumeragi::v2_transport::AuthenticatedCertifiedBodyResponse,
    durable_receipt: DurableBodyReceipt,
) -> (
    TurnLease,
    CandidateAdmission,
    AdapterEffect,
    RuntimeCandidateSemanticStatement,
) {
    let AdapterEffect::FetchBody {
        tag,
        round,
        subject,
        certificate: Some(certificate),
        certified_sources,
        ..
    } = &fetch_effect
    else {
        panic!("fresh-H1 certified Store fixture requires one certificate-backed Fetch")
    };
    let expected_sources = verified
        .context()
        .roster
        .iter()
        .map(|entry| entry.validator.clone())
        .collect::<Vec<_>>();
    assert_eq!(certified_sources, &expected_sources);
    assert_eq!(certificate.round.context_id, verified.context().id());
    assert_eq!(certificate.proposal_round, *round);
    assert_eq!(certificate.subject, *subject);
    verified
        .verify_quorum_certificate(certificate)
        .expect("authenticate fresh-H1 certified Store QC");
    assert!(matches!(
        &store_effect,
        AdapterEffect::StoreBody {
            tag: store_tag,
            round: store_round,
            subject: store_subject,
        } if store_tag == tag && store_round == round && store_subject == subject
    ));
    let response = authenticated_response.response();
    assert_eq!(response.manifest.round, *round);
    assert_eq!(response.manifest.subject, *subject);
    assert_eq!(
        durable_receipt.manifest_hash(),
        HashOf::new(&response.manifest)
    );

    let fetch_ownership = bind_adapter_effect_batch_ownership(
        core::slice::from_ref(&fetch_effect),
        vec![RuntimeEffectOwnership::fresh_for_test(*tag, 1)],
    )
    .expect("bind exact authenticated fresh-H1 Fetch")
    .pop()
    .expect("one authenticated fresh-H1 Fetch owner");
    let fetch_pending = fetch_ownership
        .exact_pending_adapter_effect_binding(&fetch_effect)
        .expect("seal authenticated fresh-H1 Fetch binding");
    let store_pending = fetch_pending
        .project_certified_fetch_store_successor(&fetch_effect, &store_effect)
        .expect("project exact authenticated Fetch-to-Store binding");
    let validate_effect = AdapterEffect::ValidateBody {
        tag: *tag,
        round: *round,
        subject: *subject,
    };
    let validate_pending = store_pending
        .project_store_validate_successor(&store_effect, &validate_effect)
        .expect("project the exact fresh-H1 Store-to-Validate binding");
    let validate_statement = validate_pending
        .candidate_statement()
        .expect("fresh-H1 Validate successor retains its semantic statement");
    let fetch_replay = CertifiedFetchReplayEvidenceV1::from_signed_response_for_test(
        &fetch_effect,
        response,
        &durable_receipt,
    )
    .expect("seal authenticated fresh-H1 CertifiedBodyResponse replay evidence");
    let store_replay = fetch_replay
        .project_store(
            &fetch_effect,
            &fetch_pending,
            &durable_receipt,
            &store_effect,
        )
        .expect("project production-strength fresh-H1 Store replay evidence");
    let candidate = store_replay
        .project_installed_store_candidate(
            InstalledBodyCandidateProjectionPermit::new(),
            verified,
            &store_effect,
            &durable_receipt,
            &store_pending,
        )
        .expect("project exact authenticated fresh-H1 Store candidate");
    let (physical_slots, universe, consumed) = candidate
        .physical_geometry
        .normalized()
        .expect("normalize authenticated fresh-H1 Store geometry");
    assert_eq!(universe, consumed);
    assert_eq!(physical_slots.len(), 1);
    let (&slot, &digest) = physical_slots
        .first_key_value()
        .expect("authenticated fresh-H1 Store owns one physical slot");
    let ordinal = 1;
    let owner = OwnerId::new(candidate.causal_root, ordinal);
    let address = ConcreteWorkAddress::new(owner, ordinal, slot)
        .expect("construct authenticated fresh-H1 Store address");
    let store = DurableStoreBody {
        address,
        effect: store_effect,
        pending: store_pending,
        durable_receipt,
        expected_manifest_hash: HashOf::new(&response.manifest),
        replay_evidence: store_replay,
    };
    assert!(store.validates(digest));
    let work = ConcreteLifecycleWork {
        digest,
        kind: ConcreteLifecycleWorkKind::DurableStoreBody(store),
    };
    assert!(work.validate_exact());
    registry
        .registry_for_test_mut()
        .install(address, digest, work)
        .unwrap_or_else(|(error, _)| panic!("install authenticated fresh-H1 Store: {error:?}"));
    let lease = TurnLease {
        id: super::super::LeaseId(1),
        ordinal,
        owner,
        key: candidate.key,
        work_class: candidate.work_class,
        stage: candidate.stage,
        rank: super::super::SchedulerRank::new(4, 0, 0, 0, 0, 0, 0, 0),
        physical_slots,
        output_reservation: None,
    };
    (lease, candidate, validate_effect, validate_statement)
}

#[cfg(feature = "bls")]
#[allow(clippy::too_many_lines)]
fn reset16_status_without_observation_clock(
    mut status: Option<wire::SumeragiV2Status>,
) -> Option<wire::SumeragiV2Status> {
    if let Some(status) = &mut status {
        status.liveness.no_progress_age_ms = 0;
        if let Some(last_progress) = &mut status.liveness.last_progress {
            last_progress.age_ms = 0;
        }
    }
    status
}

#[cfg(feature = "bls")]
#[allow(clippy::too_many_lines)]
fn reset16_fresh_h1_store_validate_marker_coalesces_authenticated_timer_authority_impl() {
    let _status_guard = crate::sumeragi::status::rbc_status_test_guard();
    crate::sumeragi::status::clear_v2_status();
    let crate::sumeragi::v2_apply::ProductionRecoveredDecisionApplyFixtureV1 {
        verified,
        manifest,
        body_store,
        validated,
        durable,
        commit_qc,
        apply_service,
        state,
        kura,
        validator_keys,
        genesis_authority: _,
        directory,
    } = crate::sumeragi::v2_apply::production_recovered_decision_apply_fixture_v1();
    let context = verified.context().clone();
    assert_eq!(context.height, 1);
    assert!(context.parent_commit_qc.is_none());
    assert_eq!(commit_qc.phase, wire::GlobalPhase::Commit);
    assert_eq!(
        commit_qc.execution_commitment,
        validated.execution_commitment()
    );
    verified
        .verify_quorum_certificate(&commit_qc)
        .expect("authenticate the exact fresh-H1 CommitQC");
    let canonical_wire = body_store
        .load_canonical_wire(&durable)
        .expect("load the exact fresh-H1 resultless proposal wire");
    let round = manifest.round;
    let subject = manifest.subject;

    let requester_index =
        usize::try_from(context.leader(round.view)).expect("fresh-H1 requester index fits usize");
    let requester = context.roster[requester_index].validator.clone();
    assert_eq!(
        requester.public_key(),
        validator_keys[requester_index].public_key()
    );
    let mut request = wire::CertifiedBodyRequest {
        round,
        subject,
        certificate: commit_qc.clone(),
        requester: requester.clone(),
        signature: Vec::new(),
    };
    request.signature = Signature::try_new(
        validator_keys[requester_index].private_key(),
        &request.signature_preimage(),
    )
    .expect("sign exact fresh-H1 CertifiedBodyRequest")
    .payload()
    .to_vec();
    let authenticated_request =
        crate::sumeragi::v2_transport::authenticate_certified_body_request_with_verified_height(
            &verified, request, &requester,
        )
        .expect("authenticate exact fresh-H1 CertifiedBodyRequest");
    let responder_index = requester_index;
    let responder = context.roster[responder_index].validator.clone();
    let mut response = wire::CertifiedBodyResponse {
        request_hash: authenticated_request.request_hash(),
        manifest: manifest.clone(),
        body: canonical_wire,
        responder: u32::try_from(responder_index).expect("small fresh-H1 responder index"),
        signature: Vec::new(),
    };
    response.signature = Signature::try_new(
        validator_keys[responder_index].private_key(),
        &response.signature_preimage(),
    )
    .expect("sign exact fresh-H1 CertifiedBodyResponse")
    .payload()
    .to_vec();
    let authenticated_response = authenticated_request
        .authenticate_response(&context, response, &responder)
        .expect("authenticate exact fresh-H1 CertifiedBodyResponse");

    let wal_path = kura
        .sumeragi_v2_storage_root()
        .join("wal")
        .join(format!("{:020}.wal", context.height));
    std::fs::create_dir_all(
        wal_path
            .parent()
            .expect("fresh-H1 Store safety WAL retains one parent"),
    )
    .expect("create the fresh-H1 Store safety-WAL parent");
    let local_validator = context.leader(round.view);
    let local_signer = validator_keys
        [usize::try_from(local_validator).expect("small fresh-H1 leader index")]
    .clone();
    let local_peer = PeerId::new(local_signer.public_key().clone());
    let (mut adapter, startup_effects) = SumeragiV2Adapter::open(
        &wal_path,
        verified.clone(),
        Some(local_validator),
        Generation::new(1),
        [0xB2; 32],
        AdapterFingerprints {
            node: Hash::new(b"reset16-fresh-h1-store-node"),
            build: Hash::new(b"reset16-fresh-h1-store-build"),
            config: Hash::new(b"reset16-fresh-h1-store-config"),
        },
        DeferredAdmissionOrdinalSource::new(2),
    )
    .expect("open the exact fresh-H1 Store adapter");
    assert!(startup_effects.is_empty());
    let fetched = adapter
        .receive_authenticated(AuthenticatedConsensusMessage::for_test(
            wire::ConsensusMessageV2::new(wire::ConsensusMessageV2Payload::QuorumCertificate(
                commit_qc.clone(),
            )),
        ))
        .expect("install the exact fresh-H1 certified Decision")
        .into_effects();
    let (fetch_effect, tag) = match fetched.as_slice() {
        [
            effect @ AdapterEffect::FetchBody {
                tag: effect_tag,
                round: effect_round,
                subject: effect_subject,
                certificate: Some(certificate),
                certified_sources,
                ..
            },
        ] if *effect_round == round
            && *effect_subject == subject
            && certificate == &commit_qc
            && certified_sources
                == &context
                    .roster
                    .iter()
                    .map(|entry| entry.validator.clone())
                    .collect::<Vec<_>>() =>
        {
            (effect.clone(), *effect_tag)
        }
        effects => panic!("unexpected fresh-H1 certified Fetch effects: {effects:?}"),
    };
    let stored = adapter
        .body_available(tag, manifest.clone())
        .expect("advance exact fresh-H1 certified body to Store")
        .into_effects();
    let store_effect = match stored.as_slice() {
        [
            effect @ AdapterEffect::StoreBody {
                tag: effect_tag,
                round: effect_round,
                subject: effect_subject,
            },
        ] if *effect_tag == tag && *effect_round == round && *effect_subject == subject => {
            effect.clone()
        }
        effects => panic!("unexpected fresh-H1 Store effects: {effects:?}"),
    };

    let mut registry = LifecycleWorkRegistryHolder::empty();
    let (lease, candidate, validate_effect, validate_statement) =
        install_reset16_certified_store_for_launch(
            &mut registry,
            &verified,
            fetch_effect.clone(),
            store_effect,
            &authenticated_response,
            durable.clone(),
        );
    let active_context = super::super::projection::lifecycle_context(&context);
    let mut coordinator = LifecycleCoordinator::new(
        active_context,
        0,
        CapacityGeometry::new(CapacityClass::ALL.into_iter().map(|class| (class, 64))),
    );
    assert!(matches!(
        coordinator.reduce_admit(AdmissionRequest::Candidate(candidate)),
        AdmissionDecision::Admitted {
            owner,
            ordinal,
            producer_turn_ordinal: None,
        } if owner == lease.owner() && ordinal == lease.ordinal()
    ));
    coordinator
        .records
        .get_mut(&lease.ordinal())
        .expect("admitted fresh-H1 Store row")
        .physical_slots = lease.physical_slots().clone();
    let ledger_directory = TempDir::new().expect("temporary fresh-H1 Store lifecycle ledger");
    coordinator
        .attach_empty_test_ledger(ledger_directory.path())
        .expect("attach empty fresh-H1 Store LedgerV1");
    let payload_directory = TempDir::new().expect("temporary fresh-H1 Store Serve payloads");
    let (payload_store, serve_payloads) =
        crate::sumeragi::v2_certified_serve_payload_store::CertifiedServePayloadStoreV1::open_lifecycle_fixture_for_test(
            payload_directory.path(),
            &context,
        )
        .expect("open empty fresh-H1 Store Serve payload owner");
    let kura_binding = crate::sumeragi::v2::RecoveredLifecycleOwnerKuraBindingV1::for_test(
        kura.as_ref(),
        Some(&local_signer),
    );
    let adapter_startup =
        crate::sumeragi::v2::ProductionLifecycleAdapterStartupV1::recovered_for_test(adapter);
    let mut owner =
        super::super::ProductionLifecycleOwnerV1::ready_validate_launch_fixture_for_test(
            verified.clone(),
            coordinator,
            registry,
            payload_store,
            serve_payloads,
            body_store,
            kura_binding,
            apply_service,
            adapter_startup,
        );
    assert!(owner.exact_recovered_body_pipeline_join_for_test());

    let leader_wire_ingress = std::sync::Arc::new(
        crate::sumeragi::FairV2Ingress::new_with_source_geometry_and_transport_frame_caps(
            64,
            640 * 1024 * 1024,
            128 * 1024 * 1024,
            32 * 1024 * 1024,
            32 * 1024 * 1024,
            32 * 1024 * 1024,
            usize::MAX,
            usize::MAX,
            usize::MAX,
            usize::MAX,
            None,
        ),
    );
    leader_wire_ingress
        .configure_roster_for_context(
            context.roster.iter().map(|entry| entry.validator.clone()),
            &context.network_id,
            context.da_layout,
        )
        .expect("configure fresh-H1 Store lifecycle ingress");
    leader_wire_ingress.require_leader_wire_lifecycle_gate();
    let output_guard = crate::sumeragi::output_guard::ConsensusOutputGuard::isolated();
    let launched_at = std::time::Instant::now();
    let kura_replica_advert_refresh = std::sync::Arc::new(
        crate::sumeragi::v2_worker::KuraReplicaAdvertRefreshOwner::from_kura(
            kura.as_ref(),
            launched_at,
        )
        .expect("bind fresh-H1 Store Kura advert source"),
    );
    let (exact_output_handoff_owner, transport_owner) =
        crate::sumeragi::v2_worker::durable_exact_output_handoff_owner_pair();
    let mut lane_work =
        crate::sumeragi::v2_lane_work::V2LaneWorkAdapter::lifecycle_finalization_fixture_for_test(
            context.clone(),
            local_peer.clone(),
            local_signer.clone(),
            std::sync::Arc::clone(&state),
            std::sync::Arc::clone(&kura),
            std::sync::Arc::clone(&output_guard),
            transport_owner,
        )
        .expect("open fresh-H1 Store lifecycle lane owner");
    let launch_inputs = super::super::ProductionLifecycleLaunchInputsV1::new(
        launched_at,
        std::time::Duration::from_secs(10),
        crate::sumeragi::v2_runtime::RuntimeQueueConfig::default(),
        crate::sumeragi::v2_effects::EffectQueueConfig::default(),
        local_peer,
        Some(local_validator),
        local_signer,
        crate::IrohaNetwork::closed_for_tests(),
        std::sync::Arc::clone(&state),
        std::sync::Arc::clone(&kura),
        None,
        64,
        8,
        64,
        std::sync::Arc::clone(&output_guard),
        std::sync::Arc::clone(&leader_wire_ingress),
        kura_replica_advert_refresh,
        exact_output_handoff_owner,
    )
    .with_accepting_exact_output_for_test();
    let mut launched = owner
        .launch(launch_inputs)
        .unwrap_or_else(|error| panic!("launch fresh-H1 Store lifecycle owner: {error}"));
    let mut setup_runner =
        crate::sumeragi::v2_runner::ProductionLifecyclePreActivationRunnerBorrowV1::for_test();
    launched
        .with_runner_setup(&mut setup_runner, |executor, _services| {
            assert!(executor.lifecycle_live_clocks_are_unarmed());
            assert_eq!(
                executor.published_lifecycle_validate_retry_ordinal_for_test(
                    &validate_effect,
                    validate_statement,
                    &durable,
                ),
                None,
                "Store launch must not preinstall its unpublished Validate marker"
            );
            Ok::<_, super::super::ProductionLifecyclePreActivationErrorV1>(())
        })
        .expect("inspect the exact fresh-H1 Store preactivation owner");
    let status_before_publication =
        reset16_status_without_observation_clock(crate::sumeragi::status::v2_status());

    let (advanced, next_rank) =
        crate::sumeragi::v2_runner::with_lifecycle_current_runner_turn_for_test(
            &context,
            crate::sumeragi::v2_runner::LifecycleRunnerRankTarget::Completion,
            |runner| match launched.drive_completion_turn(runner, &mut lane_work) {
                super::super::ProductionLifecycleCompletionTurnV1::Selected(
                    super::super::ProductionLifecycleCompletionSelectionV1::CompletionIoDispatch(
                        result,
                    ),
                ) => result.expect("publish exact fresh-H1 Store-to-Validate child"),
                super::super::ProductionLifecycleCompletionTurnV1::PassThrough(runner) => {
                    drop(runner);
                    panic!("Ready fresh-H1 Store must be selected")
                }
                super::super::ProductionLifecycleCompletionTurnV1::Selected(_) => {
                    panic!("fresh-H1 Store selected a foreign completion class")
                }
            },
        );
    assert_eq!(
        next_rank,
        crate::sumeragi::v2_runner::LifecycleRunnerRankTarget::Runtime
    );
    let super::super::ProductionCompletionDispatchV1::BodyStageAdvanced {
        parent_ordinal,
        child_ordinal,
        child,
    } = advanced
    else {
        panic!("fresh-H1 Store must publish exactly one Validate child")
    };
    assert_eq!(parent_ordinal, lease.ordinal());
    assert_eq!(child, LifecycleWorkClass::Validate);
    assert_eq!(
        launched.published_lifecycle_validate_retry_ordinal_for_test(
            &validate_effect,
            validate_statement,
            &durable,
        ),
        Some(Some(child_ordinal))
    );
    let lifecycle_before_retry = launched.published_validate_pipeline_snapshot_for_test();
    assert_eq!(lifecycle_before_retry.0.high_water(), child_ordinal);
    assert_eq!(lifecycle_before_retry.1, 1);
    assert!(!lifecycle_before_retry.2);
    assert_eq!(lifecycle_before_retry.3, 0);
    assert!(!lifecycle_before_retry.4);
    assert!(lifecycle_before_retry.5);
    assert_eq!(state.committed_height(), 0);
    assert_eq!(
        kura.exact_durable_blocks_count()
            .expect("read fresh-H1 Store durable Kura count"),
        0
    );
    assert_eq!(
        reset16_status_without_observation_clock(crate::sumeragi::status::v2_status()),
        status_before_publication,
        "Store-to-Validate publication must not change the preexisting reducer status"
    );
    assert!(!output_guard.restart_required());

    let retry_tag = EventTag::new(
        tag.height(),
        tag.view(),
        Generation::new(tag.generation().get().saturating_add(1)),
    );
    let retry_fetch = match &fetch_effect {
        AdapterEffect::FetchBody {
            round,
            subject,
            manifest,
            certified_sources,
            certificate,
            ..
        } => AdapterEffect::FetchBody {
            tag: retry_tag,
            round: *round,
            subject: *subject,
            manifest: manifest.clone(),
            certified_sources: certified_sources.clone(),
            certificate: certificate.clone(),
        },
        _ => unreachable!("fresh-H1 certified origin is one Fetch"),
    };
    let retry_validate = AdapterEffect::ValidateBody {
        tag: retry_tag,
        round,
        subject,
    };
    let retry_ownership = bind_adapter_effect_batch_ownership(
        core::slice::from_ref(&retry_fetch),
        vec![RuntimeEffectOwnership::fresh_for_test(retry_tag, 9_100)],
    )
    .expect("bind exact periodic fresh-H1 certified Fetch")
    .pop()
    .expect("one periodic fresh-H1 Fetch owner")
    .rebind_as_inherited_adapter_effect(&retry_validate)
    .expect("carry exact periodic authority into Validate");
    let retry_statement = retry_ownership
        .exact_pending_adapter_effect_binding(&retry_validate)
        .expect("seal exact periodic fresh-H1 Validate")
        .candidate_statement()
        .expect("periodic fresh-H1 Validate retains its statement");
    let coalesced = launched
        .with_runner_setup(&mut setup_runner, |executor, _services| {
            Ok::<_, super::super::ProductionLifecyclePreActivationErrorV1>(
                executor.coalesce_published_lifecycle_validate_retry_for_test(
                    retry_validate.clone(),
                    retry_ownership,
                ),
            )
        })
        .expect("borrow fresh-H1 executor for periodic retry");
    coalesced.expect("periodic fresh-H1 Validate must stutter at its durable marker");
    assert_eq!(
        launched.published_lifecycle_validate_retry_ordinal_for_test(
            &retry_validate,
            retry_statement,
            &durable,
        ),
        Some(Some(child_ordinal))
    );
    assert_eq!(
        launched.published_validate_pipeline_snapshot_for_test(),
        lifecycle_before_retry
    );
    assert_eq!(
        reset16_status_without_observation_clock(crate::sumeragi::status::v2_status()),
        status_before_publication,
        "coalesced Validate retry must not change reducer status"
    );

    let foreign_subject = wire::BlockSubject {
        parent_block_hash: subject.parent_block_hash,
        block_hash: HashOf::from_untyped_unchecked(Hash::new(b"foreign fresh-H1 retry block")),
        payload_hash: Hash::new(b"foreign fresh-H1 retry payload"),
    };
    let foreign_body_validate = AdapterEffect::ValidateBody {
        tag: retry_tag,
        round,
        subject: foreign_subject,
    };
    let foreign_body_ownership = bind_adapter_effect_batch_ownership(
        core::slice::from_ref(&retry_fetch),
        vec![RuntimeEffectOwnership::fresh_for_test(retry_tag, 9_101)],
    )
    .expect("bind authentic fresh-H1 authority for the foreign-body retry")
    .pop()
    .expect("one authentic fresh-H1 body owner")
    .rebind_as_inherited_adapter_effect(&retry_validate)
    .expect("carry authentic authority into the exact-body Validate");

    let mut foreign_authority_qc = commit_qc.clone();
    foreign_authority_qc
        .execution_commitment
        .executed_block_wire_hash = Hash::new(b"foreign fresh-H1 retry execution wire");
    let preimage = wire::Vote {
        round: foreign_authority_qc.round,
        proposal_round: foreign_authority_qc.proposal_round,
        phase: foreign_authority_qc.phase,
        subject: foreign_authority_qc.subject,
        execution_commitment: foreign_authority_qc.execution_commitment,
        signer: foreign_authority_qc.signers[0],
        signature: Vec::new(),
    }
    .signature_preimage();
    let shares = foreign_authority_qc
        .signers
        .iter()
        .map(|signer| {
            Signature::try_new(
                validator_keys[usize::try_from(*signer).expect("small fresh-H1 signer")]
                    .private_key(),
                &preimage,
            )
            .expect("sign foreign fresh-H1 retry authority")
            .payload()
            .to_vec()
        })
        .collect::<Vec<_>>();
    foreign_authority_qc.aggregate_signature = iroha_crypto::bls_normal_aggregate_signatures(
        &shares.iter().map(Vec::as_slice).collect::<Vec<_>>(),
    )
    .expect("aggregate foreign fresh-H1 retry authority");
    verified
        .verify_quorum_certificate(&foreign_authority_qc)
        .expect("cryptographically verify foreign fresh-H1 retry authority");
    let foreign_authority_fetch = AdapterEffect::FetchBody {
        tag: retry_tag,
        round,
        subject,
        manifest: None,
        certified_sources: context
            .roster
            .iter()
            .map(|entry| entry.validator.clone())
            .collect(),
        certificate: Some(foreign_authority_qc),
    };
    let foreign_authority_ownership = bind_adapter_effect_batch_ownership(
        core::slice::from_ref(&foreign_authority_fetch),
        vec![RuntimeEffectOwnership::fresh_for_test(retry_tag, 9_102)],
    )
    .expect("bind deliberately foreign fresh-H1 authority")
    .pop()
    .expect("one foreign fresh-H1 authority owner")
    .rebind_as_inherited_adapter_effect(&retry_validate)
    .expect("carry the foreign authority into exact-body Validate");
    let key = (round, subject);
    launched
        .with_runner_setup(&mut setup_runner, |executor, _services| {
            assert!(
                executor.published_lifecycle_validate_rejects_retry_for_test(
                    key,
                    &foreign_body_validate,
                    &foreign_body_ownership,
                )
            );
            Ok::<_, super::super::ProductionLifecyclePreActivationErrorV1>(())
        })
        .expect("check fresh-H1 body drift control");
    assert_eq!(
        launched.published_validate_pipeline_snapshot_for_test(),
        lifecycle_before_retry
    );
    assert_eq!(
        reset16_status_without_observation_clock(crate::sumeragi::status::v2_status()),
        status_before_publication,
        "rejected Validate body drift must not change reducer status"
    );

    launched
        .with_runner_setup(&mut setup_runner, |executor, _services| {
            assert!(
                executor.published_lifecycle_validate_rejects_retry_for_test(
                    key,
                    &retry_validate,
                    &foreign_authority_ownership,
                )
            );
            Ok::<_, super::super::ProductionLifecyclePreActivationErrorV1>(())
        })
        .expect("check fresh-H1 authority drift control");
    assert_eq!(
        launched.published_validate_pipeline_snapshot_for_test(),
        lifecycle_before_retry
    );
    assert_eq!(
        reset16_status_without_observation_clock(crate::sumeragi::status::v2_status()),
        status_before_publication,
        "rejected Validate authority drift must not change reducer status"
    );

    launched
        .with_runner_setup(&mut setup_runner, |executor, _services| {
            assert!(
                executor.published_lifecycle_validate_rejects_ordinal_for_test(
                    key,
                    child_ordinal
                        .checked_add(1)
                        .expect("fresh-H1 child ordinal has one foreign successor"),
                )
            );
            Ok::<_, super::super::ProductionLifecyclePreActivationErrorV1>(())
        })
        .expect("check fresh-H1 ordinal drift control");
    assert_eq!(
        launched.published_validate_pipeline_snapshot_for_test(),
        lifecycle_before_retry
    );
    assert_eq!(
        reset16_status_without_observation_clock(crate::sumeragi::status::v2_status()),
        status_before_publication,
        "rejected Validate ordinal drift must not change reducer status"
    );
    assert_eq!(state.committed_height(), 0);
    assert_eq!(
        kura.exact_durable_blocks_count()
            .expect("reread fresh-H1 Store durable Kura count"),
        0
    );
    assert_eq!(
        reset16_status_without_observation_clock(crate::sumeragi::status::v2_status()),
        status_before_publication,
        "all Validate retry paths must preserve the preexisting reducer status"
    );
    assert!(!output_guard.restart_required());
    drop(launched);
    drop(lane_work);
    drop(payload_directory);
    drop(ledger_directory);
    drop(directory);
    crate::sumeragi::status::clear_v2_status();
}

#[cfg(feature = "bls")]
#[test]
fn reset16_fresh_h1_store_validate_marker_coalesces_authenticated_timer_authority() {
    let handle =
        crate::sumeragi::sumeragi_thread_builder("reset16-fresh-h1-store-validate-marker-timer")
            .spawn(
                reset16_fresh_h1_store_validate_marker_coalesces_authenticated_timer_authority_impl,
            )
            .expect("spawn fresh-H1 Store-to-Validate marker regression");
    if let Err(payload) = handle.join() {
        std::panic::resume_unwind(payload);
    }
}

#[cfg(feature = "bls")]
#[allow(clippy::too_many_lines)]
fn reset16_fresh_h1_live_validate_apply_launches_and_finalizes_impl(
    drift: Reset16FreshH1ValidateApplyDrift,
) {
    let _status_guard = crate::sumeragi::status::rbc_status_test_guard();
    crate::sumeragi::status::clear_v2_status();
    assert!(crate::sumeragi::status::v2_status().is_none());
    let crate::sumeragi::v2_apply::ProductionRecoveredDecisionApplyFixtureV1 {
        verified,
        manifest,
        body_store,
        validated,
        durable,
        commit_qc,
        apply_service,
        state,
        kura,
        validator_keys,
        genesis_authority,
        directory,
    } = crate::sumeragi::v2_apply::production_recovered_decision_apply_fixture_v1();
    let context = verified.context().clone();
    assert_eq!(context.height, 1);
    assert!(context.parent_commit_qc.is_none());
    assert_eq!(commit_qc.phase, wire::GlobalPhase::Commit);
    let exact_execution_commitment = validated.execution_commitment();
    assert_eq!(commit_qc.execution_commitment, exact_execution_commitment);
    commit_qc
        .validate(&context)
        .expect("authenticate the exact aggregate genesis CommitQC");
    wire::finality::verify_quorum_certificate_with_validator_pops(
        &context,
        &commit_qc,
        verified.proofs_of_possession(),
    )
    .expect("cryptographically verify the exact aggregate genesis CommitQC");
    let foreign_commit_qc = if drift == Reset16FreshH1ValidateApplyDrift::CommitQc {
        let mut foreign = commit_qc.clone();
        foreign.execution_commitment.executed_block_wire_hash =
            Hash::new(b"reset16 fresh H1 foreign CommitQC execution wire");
        assert_ne!(foreign.execution_commitment, exact_execution_commitment);
        let signer = *foreign
            .signers
            .first()
            .expect("fresh-H1 CommitQC retains signers");
        let preimage = wire::Vote {
            round: foreign.round,
            proposal_round: foreign.proposal_round,
            phase: foreign.phase,
            subject: foreign.subject,
            execution_commitment: foreign.execution_commitment,
            signer,
            signature: Vec::new(),
        }
        .signature_preimage();
        let shares = foreign
            .signers
            .iter()
            .map(|signer| {
                Signature::try_new(
                    validator_keys[usize::try_from(*signer).expect("small fresh-H1 signer index")]
                        .private_key(),
                    &preimage,
                )
                .expect("sign the deliberately foreign fresh-H1 Commit vote")
                .payload()
                .to_vec()
            })
            .collect::<Vec<_>>();
        foreign.aggregate_signature = iroha_crypto::bls_normal_aggregate_signatures(
            &shares.iter().map(Vec::as_slice).collect::<Vec<_>>(),
        )
        .expect("aggregate the deliberately foreign fresh-H1 CommitQC");
        foreign
            .validate(&context)
            .expect("authenticate the re-signed foreign fresh-H1 CommitQC");
        wire::finality::verify_quorum_certificate_with_validator_pops(
            &context,
            &foreign,
            verified.proofs_of_possession(),
        )
        .expect("cryptographically verify the re-signed foreign fresh-H1 CommitQC");
        Some(foreign)
    } else {
        None
    };
    let genesis = body_store
        .load(&durable)
        .expect("load the exact signed height-one proposal body");
    assert_eq!(genesis.header().height().get(), 1);
    assert!(genesis.header().prev_block_hash().is_none());
    assert!(genesis.is_resultless_proposal());

    let round = manifest.round;
    let subject = manifest.subject;
    let tag = EventTag::new(round.height, round.view, Generation::new(1));
    let mut proposal = wire::Proposal {
        round,
        proposer: context.leader(round.view),
        subject,
        manifest: manifest.clone(),
        justification: wire::ProposalJustification::ParentCommit(wire::ParentCommitJustification {
            certificate: None,
        }),
        signature: Vec::new(),
    };
    let proposal_leader_index =
        usize::try_from(proposal.proposer).expect("small fresh-H1 Proposal leader index");
    proposal.signature = Signature::new(
        validator_keys[proposal_leader_index].private_key(),
        &proposal.signature_preimage(),
    )
    .payload()
    .to_vec();
    verified
        .verify_consensus_message(&wire::ConsensusMessageV2::new(
            wire::ConsensusMessageV2Payload::Proposal(proposal.clone()),
        ))
        .expect("cryptographically verify the retained fresh-H1 Proposal");
    let mut registry = LifecycleWorkRegistryHolder::empty();
    let (lease, _slot, candidate) = registry
        .install_remote_proposal_validate_body_for_launch_for_test(
            &verified,
            tag,
            proposal.clone(),
            manifest.clone(),
            validated.clone(),
        );
    let launch_retry_marker = {
        let mut markers = registry
            .registry_for_test()
            .recovered_published_validate_retry_markers();
        let (effect, pending, recovered_durable, lifecycle_ordinal) = markers
            .next()
            .expect("fresh-H1 launch carrier restores one Validate retry marker");
        assert!(markers.next().is_none());
        assert_eq!(recovered_durable, &durable);
        assert_eq!(lifecycle_ordinal, lease.ordinal());
        (
            (*effect).clone(),
            pending
                .candidate_statement()
                .expect("published fresh-H1 Validate retains its semantic statement"),
            (*recovered_durable).clone(),
            lifecycle_ordinal,
        )
    };
    let active_context = super::super::projection::lifecycle_context(&context);
    assert_eq!(candidate.key.context(), active_context.id());
    assert_eq!(candidate.key.round().height(), active_context.height());
    assert_eq!(manifest.round.context_id, context.id());
    assert_eq!(durable.context_id(), context.id());
    let mut coordinator = LifecycleCoordinator::new(
        active_context,
        0,
        CapacityGeometry::new(CapacityClass::ALL.into_iter().map(|class| (class, 64))),
    );
    assert_eq!(coordinator.active_context(), active_context);
    assert!(matches!(
        coordinator.reduce_admit(AdmissionRequest::Candidate(candidate)),
        AdmissionDecision::Admitted {
            owner,
            ordinal,
            producer_turn_ordinal: None,
        } if owner == lease.owner() && ordinal == lease.ordinal()
    ));
    coordinator
        .records
        .get_mut(&lease.ordinal())
        .expect("admitted genesis Validate completion")
        .physical_slots = lease.physical_slots().clone();
    let ledger_directory = TempDir::new().expect("temporary fresh-H1 lifecycle ledger");
    coordinator
        .attach_empty_test_ledger(ledger_directory.path())
        .expect("attach an empty fresh-H1 LedgerV1");
    let persisted_ledger = super::super::ledger::LifecycleLedgerV1::from_coordinator(&coordinator)
        .expect("project the exact persisted fresh-H1 Validate ledger");

    let wal_path = kura
        .sumeragi_v2_storage_root()
        .join("wal")
        .join(format!("{:020}.wal", context.height));
    std::fs::create_dir_all(
        wal_path
            .parent()
            .expect("fresh-H1 safety WAL retains one parent"),
    )
    .expect("create the exact fresh-H1 safety-WAL parent");
    let local_validator = context.leader(round.view);
    let local_signer = validator_keys
        [usize::try_from(local_validator).expect("small genesis leader index")]
    .clone();
    let local_peer = PeerId::new(local_signer.public_key().clone());
    let (mut adapter, startup_effects) = SumeragiV2Adapter::open_deferred_status(
        &wal_path,
        verified.clone(),
        Some(local_validator),
        tag.generation(),
        [0xA2; 32],
        AdapterFingerprints {
            node: Hash::new(b"reset16-fresh-h1-node"),
            build: Hash::new(b"reset16-fresh-h1-build"),
            config: Hash::new(b"reset16-fresh-h1-config"),
        },
        DeferredAdmissionOrdinalSource::new(2),
    )
    .expect("open the exact fresh-H1 adapter");
    assert_eq!(adapter.wire_context(), &context);
    assert!(startup_effects.is_empty());
    assert!(
        crate::sumeragi::status::v2_status().is_none(),
        "the crash-prefix adapter must not publish status before activation"
    );
    let proposal_message =
        wire::ConsensusMessageV2::new(wire::ConsensusMessageV2Payload::Proposal(proposal.clone()));
    let authenticated_proposal = adapter
        .authenticate(proposal_message)
        .expect("authenticate the retained fresh-H1 Proposal through the crash-prefix adapter");
    let fetched = adapter
        .receive_authenticated(authenticated_proposal)
        .expect("admit the exact authenticated height-one Proposal")
        .into_effects();
    assert!(matches!(
        fetched.as_slice(),
        [AdapterEffect::FetchBody {
            tag: effect_tag,
            manifest: Some(effect_manifest),
            ..
        }] if *effect_tag == tag && effect_manifest == &manifest
    ));
    assert!(
        crate::sumeragi::status::v2_status().is_none(),
        "the persisted Proposal-to-Fetch crash prefix must remain unpublished"
    );
    drop(adapter);
    assert!(
        crate::sumeragi::status::v2_status().is_none(),
        "dropping the crash-prefix adapter cannot publish status"
    );

    drop(coordinator);
    drop(registry);
    drop(body_store);
    let (reopened_ledger_store, reopened_ledger) =
        super::super::ledger::LifecycleLedgerStoreV1::open(ledger_directory.path(), active_context)
            .expect("drop and reopen the exact fresh-H1 Validate LedgerV1");
    assert_eq!(reopened_ledger, persisted_ledger);
    assert_eq!(reopened_ledger.high_water(), lease.ordinal());
    assert_eq!(reopened_ledger.records().len(), 1);
    assert_eq!(
        reopened_ledger.records()[0].work_class(),
        Some(LifecycleWorkClass::Validate)
    );
    assert_eq!(reopened_ledger.records()[0].terminal(), Some(None));
    drop(reopened_ledger_store);
    drop(reopened_ledger);

    let mut reopened_body_store = crate::sumeragi::v2_body_store::V2BodyStore::open_with_policy(
        directory.path(),
        context.clone(),
        crate::sumeragi::v2_body_store::BlockSignaturePolicy::GenesisAuthority(genesis_authority),
    )
    .expect("drop and reopen the exact fresh-H1 body store");
    reopened_body_store
        .revalidate_recovered_markers(|body| {
            apply_service.revalidate_recovered_candidate(&context, body)
        })
        .expect("semantically revalidate the reopened fresh-H1 body marker");
    assert!(
        crate::sumeragi::status::v2_status().is_none(),
        "storage-only census preparation must remain unpublished"
    );

    let payload_directory = TempDir::new().expect("temporary fresh-H1 Serve payload store");
    let (payload_store, serve_payloads) =
        crate::sumeragi::v2_certified_serve_payload_store::CertifiedServePayloadStoreV1::open_lifecycle_fixture_for_test(
            payload_directory.path(),
            &context,
        )
        .expect("open an empty fresh-H1 Serve payload owner");
    let kura_binding = crate::sumeragi::v2::RecoveredLifecycleOwnerKuraBindingV1::for_test(
        kura.as_ref(),
        Some(&local_signer),
    );
    let (adapter, startup_effects) = SumeragiV2Adapter::open_deferred_status(
        &wal_path,
        verified.clone(),
        Some(local_validator),
        tag.generation(),
        [0xA2; 32],
        AdapterFingerprints {
            node: Hash::new(b"reset16-fresh-h1-node"),
            build: Hash::new(b"reset16-fresh-h1-build"),
            config: Hash::new(b"reset16-fresh-h1-config"),
        },
        DeferredAdmissionOrdinalSource::new(2),
    )
    .expect("cold-open a genuinely fresh empty-WAL fresh-H1 adapter");
    assert_eq!(adapter.wire_context(), &context);
    assert!(startup_effects.is_empty());
    assert!(
        crate::sumeragi::status::v2_status().is_none(),
        "the genuinely cold adapter must remain unpublished"
    );
    let adapter_startup =
        crate::sumeragi::v2::ProductionLifecycleAdapterStartupV1::recovered_for_test(adapter);
    let mut owner = super::super::ProductionLifecycleOwnerV1::open_storage_only_recovered_startup(
        verified.clone(),
        ledger_directory.path(),
        reopened_body_store,
        &crate::sumeragi::v2::lifecycle_owner_config(),
        64,
        payload_store,
        serve_payloads,
        adapter_startup,
    )
    .unwrap_or_else(|error| panic!("reopen the exact fresh-H1 Validate storage cut: {error}"))
    .with_recovered_kura_binding_and_apply_service(kura_binding, apply_service);
    assert!(
        crate::sumeragi::status::v2_status().is_none(),
        "census replay and storage-only owner open must remain unpublished"
    );
    assert!(
        owner.exact_recovered_body_pipeline_join_for_test(),
        "fresh-H1 owner must satisfy the exact prelaunch body-pipeline census"
    );
    assert!(
        crate::sumeragi::status::v2_status().is_none(),
        "the exact prelaunch replay join must remain unpublished"
    );
    let leader_wire_ingress = std::sync::Arc::new(
        crate::sumeragi::FairV2Ingress::new_with_source_geometry_and_transport_frame_caps(
            64,
            640 * 1024 * 1024,
            128 * 1024 * 1024,
            32 * 1024 * 1024,
            32 * 1024 * 1024,
            32 * 1024 * 1024,
            usize::MAX,
            usize::MAX,
            usize::MAX,
            usize::MAX,
            None,
        ),
    );
    leader_wire_ingress
        .configure_roster_for_context(
            context.roster.iter().map(|entry| entry.validator.clone()),
            &context.network_id,
            context.da_layout,
        )
        .expect("configure fresh-H1 lifecycle ingress");
    leader_wire_ingress.require_leader_wire_lifecycle_gate();
    let ingress_ready = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let output_guard = crate::sumeragi::output_guard::ConsensusOutputGuard::isolated();
    let launched_at = std::time::Instant::now();
    let kura_replica_advert_refresh = std::sync::Arc::new(
        crate::sumeragi::v2_worker::KuraReplicaAdvertRefreshOwner::from_kura(
            kura.as_ref(),
            launched_at,
        )
        .expect("bind fresh-H1 Kura advert source"),
    );
    let (exact_output_handoff_owner, transport_owner) =
        crate::sumeragi::v2_worker::durable_exact_output_handoff_owner_pair();
    let mut lane_work =
        crate::sumeragi::v2_lane_work::V2LaneWorkAdapter::lifecycle_finalization_fixture_for_test(
            context.clone(),
            local_peer.clone(),
            local_signer.clone(),
            std::sync::Arc::clone(&state),
            std::sync::Arc::clone(&kura),
            std::sync::Arc::clone(&output_guard),
            transport_owner,
        )
        .expect("open the exact fresh-H1 lifecycle lane/output owner");
    let launch_inputs = super::super::ProductionLifecycleLaunchInputsV1::new(
        launched_at,
        std::time::Duration::from_secs(10),
        crate::sumeragi::v2_runtime::RuntimeQueueConfig::default(),
        crate::sumeragi::v2_effects::EffectQueueConfig::default(),
        local_peer.clone(),
        Some(local_validator),
        local_signer.clone(),
        crate::IrohaNetwork::closed_for_tests(),
        std::sync::Arc::clone(&state),
        std::sync::Arc::clone(&kura),
        None,
        64,
        8,
        64,
        std::sync::Arc::clone(&output_guard),
        std::sync::Arc::clone(&leader_wire_ingress),
        kura_replica_advert_refresh,
        exact_output_handoff_owner,
    )
    .with_accepting_exact_output_for_test();
    let mut launched = owner
        .launch(launch_inputs)
        .unwrap_or_else(|error| panic!("launch the exact fresh-H1 lifecycle owner: {error}"));
    assert!(
        crate::sumeragi::status::v2_status().is_none(),
        "real owner launch must remain unpublished before activation"
    );
    let mut setup_runner =
        crate::sumeragi::v2_runner::ProductionLifecyclePreActivationRunnerBorrowV1::for_test();
    let setup_tag = launched
        .with_runner_setup(&mut setup_runner, |executor, services| {
            assert_eq!(executor.context(), &context);
            assert!(services.matches_lifecycle_height_context_for_test(&context));
            assert!(services.matches_lifecycle_executor_output_guard(executor));
            assert!(executor.lifecycle_live_clocks_are_unarmed());
            assert_eq!(
                executor.published_lifecycle_validate_retry_ordinal_for_test(
                    &launch_retry_marker.0,
                    launch_retry_marker.1,
                    &launch_retry_marker.2,
                ),
                Some(Some(launch_retry_marker.3)),
                "real launch must restore the recovered Validate marker before clocks arm"
            );
            Ok::<_, super::super::ProductionLifecyclePreActivationErrorV1>(executor.current_tag())
        })
        .expect("borrow the exact fresh-H1 launched stack");
    assert_eq!(setup_tag.height(), 1);
    assert!(
        crate::sumeragi::status::v2_status().is_none(),
        "preactivation runner setup must remain unpublished"
    );

    if drift == Reset16FreshH1ValidateApplyDrift::None {
        let (prepared_directive, local_proposal_state) = launched
            .initialize_recovered_local_proposal(setup_runner)
            .expect("prepare the active fresh-H1 runner");
        assert_eq!(prepared_directive.tag(), setup_tag);
        let activation =
            crate::sumeragi::v2_runner::ProductionLifecycleRunnerActivationV1::current_height_for_test(
                std::sync::Arc::clone(&ingress_ready),
                std::sync::Arc::clone(&leader_wire_ingress),
            );
        assert!(
            crate::sumeragi::status::v2_status().is_none(),
            "activation is the first permitted status publication boundary"
        );
        let mut activated = launched
            .activate(std::time::Instant::now(), activation, local_proposal_state)
            .unwrap_or_else(|error| {
                panic!("activate the fresh-H1 lifecycle before Validate: {error}")
            });
        let activated_status = crate::sumeragi::status::v2_status()
            .expect("successful activation publishes the first fresh-H1 status");
        assert_eq!(activated_status.height, 1);
        assert_eq!(activated_status.height_context_id, context.id());
        let commit_message = wire::ConsensusMessageV2::new(
            wire::ConsensusMessageV2Payload::QuorumCertificate(commit_qc.clone()),
        );
        verified
            .verify_consensus_message(&commit_message)
            .expect("authenticate the post-launch fresh-H1 CommitQC ingress");
        assert_eq!(
            leader_wire_ingress
                .try_push(
                    crate::sumeragi::InboundBlockMessage::from_authenticated_peer(
                        crate::sumeragi::BlockMessage::V2(commit_message),
                        local_peer.clone(),
                    )
                )
                .expect("enqueue the post-launch fresh-H1 CommitQC"),
            crate::sumeragi::FairV2IngressPushDisposition::Enqueued
        );
        let mut active_runner =
            crate::sumeragi::v2_runner::ProductionLifecycleActiveRunnerBorrowV1::for_test();
        let mut block_sync_server =
            crate::sumeragi::v2_block_sync::V2BlockSyncServer::new(context.network_id.clone(), 64)
                .expect("open fresh-H1 block-sync server");
        let mut block_sync = crate::sumeragi::v2_block_sync::V2BlockSyncDiscovery::new(
            context.clone(),
            local_peer.clone(),
            64,
        )
        .expect("open fresh-H1 block-sync discovery");
        let mut block_sync_request = None;
        let mut npos_vrf = crate::sumeragi::v2_npos::V2NposVrfLifecycle::open(
            &context,
            state.as_ref(),
            Some(local_validator),
            &local_signer,
        )
        .expect("open fresh-H1 NPoS lifecycle");
        let (commit_turn, after_commit_ingress) =
            crate::sumeragi::v2_runner::with_lifecycle_current_runner_turn_for_test(
                &context,
                crate::sumeragi::v2_runner::LifecycleRunnerRankTarget::Ingress,
                |runner| match activated.drive_ingress_turn(runner) {
                    super::super::ProductionLifecycleIngressTurnV1::Ordinary(turn) => turn,
                    super::super::ProductionLifecycleIngressTurnV1::PassThrough(runner) => {
                        drop(runner);
                        panic!("the authenticated fresh-H1 CommitQC must enter ordinary ingress")
                    }
                    super::super::ProductionLifecycleIngressTurnV1::Selected(_) => {
                        panic!("the authenticated fresh-H1 CommitQC cannot select recovery work")
                    }
                },
            );
        assert_eq!(
            after_commit_ingress,
            crate::sumeragi::v2_runner::LifecycleRunnerRankTarget::Completion
        );
        assert!(!commit_turn.has_prepared_serve_for_test());
        assert_eq!(
            activated
                .consume_prepared_ordinary_ingress_turn(
                    &mut active_runner,
                    commit_turn,
                    &mut lane_work,
                    kura.as_ref(),
                    &local_signer,
                    &mut block_sync_server,
                    &mut block_sync,
                    &mut block_sync_request,
                    &mut npos_vrf,
                )
                .expect("consume the authenticated post-launch fresh-H1 CommitQC"),
            crate::sumeragi::v2_runner::ordinary_ingress_consumer::ProductionPreparedOrdinaryIngressConsumptionV1::Continue
        );
        assert_eq!(leader_wire_ingress.len(), 0);
        assert!(
            activated.live_decision_apply_identity_for_test().is_none(),
            "authenticated CommitQC ingress alone cannot synthesize a lifecycle Apply child"
        );
        assert!(!output_guard.restart_required());
        let (_lane_relay_tx, lane_relay_rx) = std::sync::mpsc::channel();
        let control_queue_capacity = 64;
        let round_timeout = std::time::Duration::from_secs(10);
        let retransmit_interval = std::time::Duration::from_millis(100);
        let mut next_lane_retransmit = launched_at;
        let pending_queue_plan_admission_dirty = std::sync::atomic::AtomicBool::new(false);
        let (events_sender, _events_receiver) = tokio::sync::broadcast::channel(64);
        let queue = std::sync::Arc::new(crate::queue::Queue::from_config(
            iroha_config::parameters::actual::Queue::default(),
            events_sender.clone(),
        ));
        let candidate_limits = crate::sumeragi::v2_candidate::CandidateLimits::new(
            std::num::NonZeroUsize::new(64).expect("nonzero fresh-H1 transaction limit"),
            std::num::NonZeroUsize::new(64 * 1024 * 1024).expect("nonzero fresh-H1 payload limit"),
            std::num::NonZeroUsize::new(64).expect("nonzero fresh-H1 queue scan"),
        )
        .expect("valid fresh-H1 candidate limits");
        let block_cadence = state.sumeragi_block_cadence();
        let mut canonical_lane_body_recovered = false;
        let mut cleanup_supervisor = crate::sumeragi::v2_worker::V2CleanupSupervisor::default();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
        let mut claim = crate::sumeragi::v2_runner::LifecycleProducerClaimDispositionV1::initial();
        let mut saw_validate_queued = false;
        let mut saw_published_successor = false;
        let mut saw_live_apply_child = false;
        let mut saw_apply_queued = false;
        let mut runner_decision_cleanup_count = 0_u8;
        let mut apply_terminal_turns = 0_u8;
        let mut ready_live_key = None;
        let mut applied_live_key = None;
        let mut activated_owner = Some(activated);
        let mut lane_work_owner = Some(lane_work);
        let mut resume_after_authenticated_ingress = true;
        loop {
            let resumed_authenticated_ingress = resume_after_authenticated_ingress;
            let cycle = crate::sumeragi::v2_runner::lifecycle_run_inner::drive_lifecycle_outer_cycle_for_test(
                activated_owner
                    .take()
                    .expect("fresh-H1 outer cycle retains its activated owner"),
                &mut active_runner,
                &leader_wire_ingress,
                &lane_relay_rx,
                lane_work_owner
                    .take()
                    .expect("fresh-H1 outer cycle retains its lane-work owner"),
                kura.as_ref(),
                &local_signer,
                &mut block_sync_server,
                &mut block_sync,
                &mut block_sync_request,
                &mut npos_vrf,
                claim,
                control_queue_capacity,
                &mut next_lane_retransmit,
                round_timeout,
                retransmit_interval,
                &pending_queue_plan_admission_dirty,
                output_guard.as_ref(),
                &context,
                state.as_ref(),
                &queue,
                &events_sender,
                candidate_limits,
                Some(local_validator),
                launched_at,
                block_cadence,
                Some(&genesis),
                &mut canonical_lane_body_recovered,
                &mut cleanup_supervisor,
                resume_after_authenticated_ingress,
                &mut applied_live_key,
                |activated, active_runner, _lane_work, key| {
                    apply_terminal_turns = apply_terminal_turns
                        .checked_add(1)
                        .expect("bounded fresh-H1 terminal drain count");
                    assert_eq!(
                        activated.live_decision_apply_pipeline_for_test(key),
                        (None, false, true, false, true)
                    );
                    assert_eq!(
                        ready_live_key,
                        Some(key),
                        "the physical Applied key must equal the previously Ready live child"
                    );
                    saw_live_apply_child = true;
                    saw_apply_queued = true;
                    assert!(
                        activated.ready_for_finalized_rollover(active_runner),
                        "the shared production continuation finalizes only an exact ready owner"
                    );
                    Ok(())
                },
                |receipt, artifact, _lane_work| {
                    assert_eq!(receipt.height(), 1);
                    assert_eq!(receipt.context_id(), context.id());
                    assert_eq!(artifact.subject, subject);
                    let mut successor = context.clone();
                    successor.height = 2;
                    successor.parent_commit_qc = Some(artifact.commit_qc.clone());
                    successor.validate().expect(
                        "fresh-H1 finalized output binds a valid height-two successor context",
                    );
                    Ok((successor, ()))
                },
            )
            .expect("drive one exact production fresh-H1 outer cycle");
            let (
                disposition,
                cleaned,
                _outer_runtime_yield,
                finalized,
            ) = match cycle {
                crate::sumeragi::v2_runner::lifecycle_run_inner::LifecycleOuterCycleForTestV1::Continue {
                    activated: next_activated,
                    lane_work: next_lane_work,
                    disposition,
                    cleanup_count,
                    lifecycle_yield,
                } => {
                    activated_owner = Some(next_activated);
                    lane_work_owner = Some(next_lane_work);
                    (disposition, cleanup_count, lifecycle_yield, None)
                }
                crate::sumeragi::v2_runner::lifecycle_run_inner::LifecycleOuterCycleForTestV1::Finalized {
                    disposition,
                    cleanup_count,
                    prepared_successor: (),
                    retained_merge_sidecars,
                    cleanup,
                } => {
                    assert!(cleanup.cleanup().warnings().is_empty());
                    assert!(cleanup.wal_retirement_warning().is_none());
                    drop(retained_merge_sidecars);
                    (disposition, cleanup_count, false, Some(()))
                }
            };
            runner_decision_cleanup_count = runner_decision_cleanup_count
                .checked_add(cleaned)
                .expect("bounded fresh-H1 runner cleanup count");
            assert!(
                runner_decision_cleanup_count <= 1,
                "one durable Decision has exactly one runner cleanup"
            );
            claim = disposition.producer_claim();
            if resumed_authenticated_ingress {
                assert!(
                    finalized.is_none(),
                    "certified progress cannot finalize before the Ready Validate completion"
                );
                assert_eq!(
                    claim,
                    crate::sumeragi::v2_runner::LifecycleProducerClaimDispositionV1::Eligible,
                    "the authenticated Ingress tail cannot acquire the Ready Validate lease"
                );
                let certified_progress = activated_owner
                    .as_mut()
                    .expect("the authenticated Ingress tail retains its activated owner")
                    .with_runner_runtime(
                        &mut active_runner,
                        |_owner, executor, _services, _local_proposal| {
                            executor.current_runtime_decision_is_protected_for_test()
                        },
                    );
                assert!(
                    activated_owner
                        .as_ref()
                        .expect("the authenticated Ingress tail retains its activated owner")
                        .live_decision_apply_identity_for_test()
                        .is_none(),
                    "certified progress alone cannot synthesize a lifecycle Apply child"
                );
                if certified_progress && runner_decision_cleanup_count == 1 {
                    resume_after_authenticated_ingress = false;
                }
                assert!(!output_guard.restart_required());
                assert!(
                    std::time::Instant::now() < deadline,
                    "timed out establishing certified progress before Ready Validate"
                );
                std::thread::yield_now();
                continue;
            }
            if finalized.is_some() {
                assert_eq!(
                    claim,
                    crate::sumeragi::v2_runner::LifecycleProducerClaimDispositionV1::ApplyTerminalSettled,
                    "only the terminal Apply claim may finalize fresh H1"
                );
                assert!(disposition.terminal_settlement_stops_runtime());
                break;
            }
            let activated = activated_owner
                .as_mut()
                .expect("a continuing fresh-H1 cycle restores its activated owner");
            match claim {
                crate::sumeragi::v2_runner::LifecycleProducerClaimDispositionV1::Eligible => {}
                crate::sumeragi::v2_runner::LifecycleProducerClaimDispositionV1::AwaitingCompletion => {
                    saw_validate_queued = true;
                    assert!(disposition.requires_yield());
                }
                crate::sumeragi::v2_runner::LifecycleProducerClaimDispositionV1::AwaitingValidateSuccessor {
                    ordinal,
                }
                | crate::sumeragi::v2_runner::LifecycleProducerClaimDispositionV1::AwaitingValidateFence {
                    ordinal,
                    ..
                } => {
                    assert_eq!(ordinal, lease.ordinal());
                    saw_published_successor = true;
                    assert!(disposition.requires_yield());
                }
                crate::sumeragi::v2_runner::LifecycleProducerClaimDispositionV1::AwaitingLiveApplyQueue {
                    parent_ordinal,
                    child_ordinal,
                } => {
                    assert_eq!(parent_ordinal, lease.ordinal());
                    assert!(
                        runner_decision_cleanup_count == 1,
                        "the exact runner cleanup must precede live Apply re-exposure"
                    );
                    let released = activated
                        .published_lifecycle_validate_retry_ordinal_for_test(
                            &launch_retry_marker.0,
                            launch_retry_marker.1,
                            &launch_retry_marker.2,
                        );
                    assert_eq!(
                        released,
                        None,
                        "pre-Validate Decision cleanup plus durable Validate-to-Apply publication fully retires the exact marker"
                    );
                    let key = activated
                        .live_decision_apply_identity_for_test()
                        .expect("fresh-H1 live Apply is reconciled after exact child publication");
                    assert_eq!(
                        applied_live_key,
                        None,
                        "the Applied observer cannot fire while the live child is only Ready"
                    );
                    assert!(
                        ready_live_key.replace(key).is_none(),
                        "one fresh-H1 height exposes exactly one Ready live Apply key"
                    );
                    assert_eq!(key.lifecycle_ordinal(), child_ordinal);
                    assert_eq!(key.lineage(), LifecycleDecisionApplyLineageV1::Live);
                    assert!(key.matches_height_context(&context));
                    assert_eq!(
                        activated.live_decision_apply_pipeline_for_test(key),
                        (Some(key), false, false, false, false)
                    );
                    saw_live_apply_child = true;
                    assert!(disposition.requires_yield());
                }
                crate::sumeragi::v2_runner::LifecycleProducerClaimDispositionV1::AwaitingApplyCompletion => {
                    assert_eq!(
                        applied_live_key,
                        None,
                        "the Applied observer cannot fire before physical completion settlement"
                    );
                    let key = ready_live_key.expect("Apply queue follows the exact Ready live child");
                    let exact_pipeline = activated.live_decision_apply_pipeline_for_test(key);
                    assert_eq!(exact_pipeline, (Some(key), true, false, true, false));
                    let foreign_lineage = key.with_lineage_for_test(
                        LifecycleDecisionApplyLineageV1::Recovered,
                    );
                    assert_eq!(
                        activated.live_decision_apply_pipeline_for_test(foreign_lineage),
                        (Some(key), false, false, true, false),
                        "Recovered lineage cannot claim or clear the exact live Apply"
                    );
                    assert_eq!(
                        activated.live_decision_apply_pipeline_for_test(key),
                        exact_pipeline,
                        "foreign-lineage inspection must leave the live Apply unchanged"
                    );
                    saw_apply_queued = true;
                    assert!(disposition.requires_yield());
                }
                crate::sumeragi::v2_runner::LifecycleProducerClaimDispositionV1::ApplyTerminalSettled => {
                    apply_terminal_turns = apply_terminal_turns
                        .checked_add(1)
                        .expect("bounded fresh-H1 terminal drain count");
                    if apply_terminal_turns == 1 {
                        assert!(
                            disposition.terminal_settlement_stops_runtime(),
                            "Applied must stop the adjacent Runtime turn"
                        );
                    }
                    let key = applied_live_key
                        .expect("terminal settlement follows the exact physical Applied key");
                    assert_eq!(ready_live_key, Some(key));
                    assert_eq!(
                        activated.live_decision_apply_pipeline_for_test(key),
                        (None, false, true, false, true)
                    );
                    assert!(
                        !activated.ready_for_finalized_rollover(&mut active_runner),
                        "a ready terminal owner must finalize inside the shared continuation"
                    );
                }
                crate::sumeragi::v2_runner::LifecycleProducerClaimDispositionV1::AwaitingReplayCompletion => {
                    panic!("fresh-H1 Apply cannot enter Certified-Serve replay")
                }
            }
            assert!(!output_guard.restart_required());
            assert!(
                std::time::Instant::now() < deadline,
                "timed out driving the production fresh-H1 lifecycle"
            );
            std::thread::yield_now();
        }
        assert!(saw_validate_queued);
        assert!(saw_published_successor);
        assert_eq!(runner_decision_cleanup_count, 1);
        assert!(saw_live_apply_child);
        assert!(saw_apply_queued);
        assert_eq!(
            applied_live_key, ready_live_key,
            "the physical Applied transition must retain the exact Ready live key"
        );
        assert!(
            apply_terminal_turns >= 1,
            "the shared production continuation must observe terminal Apply settlement"
        );
        assert_eq!(state.committed_height(), 1);
        assert_eq!(
            kura.exact_durable_blocks_count()
                .expect("read exact production fresh-H1 durable Kura count"),
            1
        );
        assert!(!output_guard.restart_required());
        let status = crate::sumeragi::status::v2_status()
            .expect("active fresh-H1 terminal publishes one status snapshot");
        assert_eq!(status.height, 1);
        assert_eq!(status.height_context_id, context.id());
        assert_eq!(status.phase, wire::SumeragiV2StatusPhase::PendingApply);
        assert_eq!(status.body_state, wire::SumeragiV2BodyState::Applied);
        assert_eq!(status.last_committed_height, 1);
        assert_eq!(status.last_committed_subject, Some(subject));
        assert!(status.last_commit_qc.as_ref().is_some_and(|certificate| {
            certificate.certificate.subject == subject
                && certificate.certificate.phase == wire::GlobalPhase::Commit
                && certificate.certificate.round.height == 1
        }));
        drop(payload_directory);
        drop(ledger_directory);
        drop(directory);
        crate::sumeragi::status::clear_v2_status();
        return;
    }

    let (validate_queued, after_validate_queue) =
        crate::sumeragi::v2_runner::with_lifecycle_current_runner_turn_for_test(
            &context,
            crate::sumeragi::v2_runner::LifecycleRunnerRankTarget::Completion,
            |runner| match launched.drive_completion_turn(runner, &mut lane_work) {
                super::super::ProductionLifecycleCompletionTurnV1::Selected(
                    super::super::ProductionLifecycleCompletionSelectionV1::CompletionIoDispatch(
                        result,
                    ),
                ) => result.expect("queue the real fresh-H1 Validate worker"),
                super::super::ProductionLifecycleCompletionTurnV1::PassThrough(runner) => {
                    drop(runner);
                    panic!("the Ready fresh-H1 Validate body must be selected")
                }
                super::super::ProductionLifecycleCompletionTurnV1::Selected(_) => {
                    panic!("the fresh-H1 Validate body selected a foreign lifecycle class")
                }
            },
        );
    assert_eq!(
        after_validate_queue,
        crate::sumeragi::v2_runner::LifecycleRunnerRankTarget::Runtime
    );
    assert_eq!(
        validate_queued,
        super::super::ProductionCompletionDispatchV1::ValidateQueued {
            ordinal: lease.ordinal(),
        }
    );
    let validate_deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let (published, after_validate_completion) =
            crate::sumeragi::v2_runner::with_lifecycle_current_runner_turn_for_test(
                &context,
                crate::sumeragi::v2_runner::LifecycleRunnerRankTarget::Completion,
                |runner| {
                    match launched.drive_completion_turn(runner, &mut lane_work) {
                    super::super::ProductionLifecycleCompletionTurnV1::Selected(
                        super::super::ProductionLifecycleCompletionSelectionV1::LifecycleValidatePublished { .. },
                    ) => true,
                    super::super::ProductionLifecycleCompletionTurnV1::PassThrough(runner) => {
                        drop(runner);
                        false
                    }
                    super::super::ProductionLifecycleCompletionTurnV1::Selected(_) => {
                        panic!("fresh-H1 Validate worker selected a foreign completion")
                    }
                }
                },
            );
        assert_eq!(
            after_validate_completion,
            crate::sumeragi::v2_runner::LifecycleRunnerRankTarget::Runtime
        );
        if published {
            break;
        }
        assert!(
            std::time::Instant::now() < validate_deadline,
            "timed out waiting for the real fresh-H1 Validate worker"
        );
        std::thread::yield_now();
    }

    let (runtime_reconciled, after_runtime) =
        crate::sumeragi::v2_runner::with_lifecycle_current_runner_turn_for_test(
            &context,
            crate::sumeragi::v2_runner::LifecycleRunnerRankTarget::Runtime,
            |runner| {
                assert_eq!(
                    runner.target(),
                    crate::sumeragi::v2_runner::LifecycleRunnerRankTarget::Runtime
                );
                let reconciled = launched
                    .with_runner_setup(&mut setup_runner, |executor, services| {
                        assert_eq!(
                            executor
                                .consume_effects(Vec::new(), services)
                                .unwrap_or_else(|error| {
                                    panic!(
                                        "reconcile the exact fresh-H1 zero-effect Decision frontier: {error}"
                                    )
                                }),
                            0
                        );
                        Ok::<_, super::super::ProductionLifecyclePreActivationErrorV1>(
                            executor.current_runtime_decision_is_protected_for_test(),
                        )
                    })
                    .expect("retain the exact closed-ingress preactivation owner");
                drop(runner);
                reconciled
            },
        );
    assert_eq!(
        after_runtime,
        crate::sumeragi::v2_runner::LifecycleRunnerRankTarget::Ingress
    );
    assert!(
        runtime_reconciled,
        "fresh-H1 Runtime rank must install the exact protected Decision"
    );
    assert!(
        crate::sumeragi::status::v2_status().is_none(),
        "the preactivation drift boundary must remain unpublished"
    );

    if drift == Reset16FreshH1ValidateApplyDrift::BodyFrame {
        super::super::body_pipeline_transition::
            tamper_next_apply_body_frame_for_current_thread_for_test();
    }
    if let Some(foreign) = foreign_commit_qc {
        super::super::body_pipeline_transition::
            tamper_next_apply_commit_qc_for_current_thread_for_test(foreign);
    }
    if drift != Reset16FreshH1ValidateApplyDrift::None {
        let (selection, after_failure) =
            crate::sumeragi::v2_runner::with_lifecycle_current_runner_turn_for_test(
                &context,
                crate::sumeragi::v2_runner::LifecycleRunnerRankTarget::Completion,
                |runner| match launched.drive_completion_turn(runner, &mut lane_work) {
                    super::super::ProductionLifecycleCompletionTurnV1::Selected(selection) => {
                        selection
                    }
                    super::super::ProductionLifecycleCompletionTurnV1::PassThrough(runner) => {
                        drop(runner);
                        panic!("authenticated fresh-H1 drift cannot pass through")
                    }
                },
            );
        assert_eq!(
            after_failure,
            crate::sumeragi::v2_runner::LifecycleRunnerRankTarget::Runtime
        );
        assert!(selection.restart_required());
        assert!(output_guard.restart_required());
        let retained_marker = launched.published_lifecycle_validate_retry_ordinal_for_test(
            &launch_retry_marker.0,
            launch_retry_marker.1,
            &launch_retry_marker.2,
        );
        assert_eq!(
            retained_marker,
            Some(Some(launch_retry_marker.3)),
            "pre-publication drift cannot release the durable Validate marker"
        );
        assert!(launched.failed_validate_apply_pipeline_is_empty_for_test());
        assert_eq!(state.committed_height(), 0);
        assert_eq!(
            kura.exact_durable_blocks_count()
                .expect("read drifted fresh-H1 durable Kura count"),
            0
        );
        assert!(
            crate::sumeragi::status::v2_status().is_none(),
            "preactivation BodyFrame/QC drift must fail closed without publishing status"
        );
        drop(launched);
        drop(lane_work);
        drop(payload_directory);
        drop(ledger_directory);
        drop(directory);
        crate::sumeragi::status::clear_v2_status();
        return;
    }

    let (advanced, after_validate) =
        crate::sumeragi::v2_runner::with_lifecycle_current_runner_turn_for_test(
            &context,
            crate::sumeragi::v2_runner::LifecycleRunnerRankTarget::Completion,
            |runner| match launched.drive_completion_turn(runner, &mut lane_work) {
                super::super::ProductionLifecycleCompletionTurnV1::Selected(
                    super::super::ProductionLifecycleCompletionSelectionV1::CompletionIoDispatch(
                        result,
                    ),
                ) => result.expect("publish the exact fresh-H1 Validate-to-Apply child"),
                super::super::ProductionLifecycleCompletionTurnV1::PassThrough(runner) => {
                    drop(runner);
                    panic!("the Ready fresh-H1 Validate completion must be selected")
                }
                super::super::ProductionLifecycleCompletionTurnV1::Selected(_) => {
                    panic!("the Ready fresh-H1 Validate selected a foreign lifecycle class")
                }
            },
        );
    assert_eq!(
        after_validate,
        crate::sumeragi::v2_runner::LifecycleRunnerRankTarget::Runtime
    );
    let super::super::ProductionCompletionDispatchV1::BodyStageAdvanced {
        parent_ordinal,
        child_ordinal: _,
        child,
    } = advanced
    else {
        panic!("fresh-H1 Validate must publish one typed live Apply child")
    };
    assert_eq!(parent_ordinal, lease.ordinal());
    assert_eq!(child, LifecycleWorkClass::Apply);
    let released_marker = launched.published_lifecycle_validate_retry_ordinal_for_test(
        &launch_retry_marker.0,
        launch_retry_marker.1,
        &launch_retry_marker.2,
    );
    assert_eq!(released_marker, Some(None));
    let live_key = launched
        .live_decision_apply_identity_for_test()
        .expect("fresh-H1 live Apply is reconciled into the exact executor owner");
    let child_ordinal = live_key.lifecycle_ordinal();
    assert_eq!(live_key.lineage(), LifecycleDecisionApplyLineageV1::Live);
    assert!(live_key.matches_height_context(&context));
    assert_eq!(
        launched.live_decision_apply_pipeline_for_test(live_key),
        (Some(live_key), false, false, false, false)
    );

    let (queued, after_queue) =
        crate::sumeragi::v2_runner::with_lifecycle_current_runner_turn_for_test(
            &context,
            crate::sumeragi::v2_runner::LifecycleRunnerRankTarget::Completion,
            |runner| match launched.drive_completion_turn(runner, &mut lane_work) {
                super::super::ProductionLifecycleCompletionTurnV1::Selected(
                    super::super::ProductionLifecycleCompletionSelectionV1::CompletionIoDispatch(
                        result,
                    ),
                ) => result.expect("queue the exact fresh-H1 live Apply"),
                super::super::ProductionLifecycleCompletionTurnV1::PassThrough(runner) => {
                    drop(runner);
                    panic!("the Ready fresh-H1 live Apply must be selected")
                }
                super::super::ProductionLifecycleCompletionTurnV1::Selected(_) => {
                    panic!("the fresh-H1 live Apply selected a foreign lifecycle class")
                }
            },
        );
    assert_eq!(
        after_queue,
        crate::sumeragi::v2_runner::LifecycleRunnerRankTarget::Runtime
    );
    assert_eq!(
        queued,
        super::super::ProductionCompletionDispatchV1::ApplyQueued {
            ordinal: child_ordinal,
        }
    );
    assert_eq!(
        launched.live_decision_apply_pipeline_for_test(live_key),
        (Some(live_key), true, false, true, false)
    );

    let completion_deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let (applied, after_completion) =
            crate::sumeragi::v2_runner::with_lifecycle_current_runner_turn_for_test(
                &context,
                crate::sumeragi::v2_runner::LifecycleRunnerRankTarget::Completion,
                |runner| {
                    match launched.drive_completion_turn(runner, &mut lane_work) {
                    super::super::ProductionLifecycleCompletionTurnV1::Selected(
                        super::super::ProductionLifecycleCompletionSelectionV1::RecoveredDecisionApplyApplied,
                    ) => true,
                    super::super::ProductionLifecycleCompletionTurnV1::PassThrough(runner) => {
                        drop(runner);
                        false
                    }
                    super::super::ProductionLifecycleCompletionTurnV1::Selected(
                        super::super::ProductionLifecycleCompletionSelectionV1::RecoveredDecisionApplyCompletionDeferred,
                    ) => panic!("the fresh-H1 block cannot require a merge-sidecar retry"),
                    super::super::ProductionLifecycleCompletionTurnV1::Selected(_) => {
                        panic!("the fresh-H1 Apply selected a foreign completion class")
                    }
                }
                },
            );
        assert_eq!(
            after_completion,
            crate::sumeragi::v2_runner::LifecycleRunnerRankTarget::Runtime
        );
        if applied {
            break;
        }
        assert!(
            std::time::Instant::now() < completion_deadline,
            "timed out waiting for the real fresh-H1 Apply worker"
        );
        std::thread::yield_now();
    }
    assert_eq!(
        launched.live_decision_apply_pipeline_for_test(live_key),
        (None, false, true, false, true)
    );
    assert_eq!(state.committed_height(), 1);
    assert_eq!(
        kura.exact_durable_blocks_count()
            .expect("read exact fresh-H1 durable Kura count"),
        1
    );
    assert!(!output_guard.restart_required());

    let (prepared_directive, local_proposal_state) = launched
        .initialize_recovered_local_proposal(setup_runner)
        .expect("prepare fresh-H1 runner activation after terminal Apply");
    assert_eq!(prepared_directive.tag(), setup_tag);
    let activation =
        crate::sumeragi::v2_runner::ProductionLifecycleRunnerActivationV1::current_height_for_test(
            std::sync::Arc::clone(&ingress_ready),
            std::sync::Arc::clone(&leader_wire_ingress),
        );
    let activated = launched
        .activate(std::time::Instant::now(), activation, local_proposal_state)
        .unwrap_or_else(|error| panic!("activate the finalized fresh-H1 lifecycle: {error}"));
    assert!(ingress_ready.load(std::sync::atomic::Ordering::Acquire));
    let status = crate::sumeragi::status::v2_status()
        .expect("fresh-H1 terminal activation publishes one status snapshot");
    assert_eq!(status.height, 1);
    assert_eq!(status.height_context_id, context.id());
    assert!(!output_guard.restart_required());
    drop(activated);
    drop(lane_work);
    drop(payload_directory);
    drop(ledger_directory);
    drop(directory);
    crate::sumeragi::status::clear_v2_status();
}

#[cfg(feature = "bls")]
#[test]
fn reset16_fresh_h1_live_validate_apply_launches_and_finalizes() {
    let handle =
        crate::sumeragi::sumeragi_thread_builder("reset16-fresh-h1-live-validate-apply-terminal")
            .spawn(|| {
                reset16_fresh_h1_live_validate_apply_launches_and_finalizes_impl(
                    Reset16FreshH1ValidateApplyDrift::None,
                )
            })
            .expect("spawn fresh-H1 launch regression on the consensus stack");
    if let Err(payload) = handle.join() {
        std::panic::resume_unwind(payload);
    }
}

#[cfg(feature = "bls")]
#[test]
fn reset16_fresh_h1_rejects_body_frame_or_qc_drift_before_publication() {
    for (name, drift) in [
        (
            "reset16-fresh-h1-validate-apply-body-frame-drift",
            Reset16FreshH1ValidateApplyDrift::BodyFrame,
        ),
        (
            "reset16-fresh-h1-validate-apply-commit-qc-drift",
            Reset16FreshH1ValidateApplyDrift::CommitQc,
        ),
    ] {
        let handle = crate::sumeragi::sumeragi_thread_builder(name)
            .spawn(move || reset16_fresh_h1_live_validate_apply_launches_and_finalizes_impl(drift))
            .expect("spawn fresh-H1 drift regression on the consensus stack");
        if let Err(payload) = handle.join() {
            std::panic::resume_unwind(payload);
        }
    }
}
