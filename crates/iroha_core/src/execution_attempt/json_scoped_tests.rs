// Original JSON scope identity, source custody and retry controls.
#[test]
fn json_scoped_refusal_preserves_original_context_source_and_retry() {
    use iroha_allocation::{AllocationBudget, ChargedBuffer};
    use norito::core::{DecodeBudgetContext, classify_decode_attempt, with_decode_limits_measured};
    let limits = |bytes| norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, bytes, 32);
    let literal = b"\"original finite JSON\"";
    let (decoded, usage) = with_decode_limits_measured(limits(usize::MAX), || {
        norito::json::from_json::<String>(std::str::from_utf8(literal).unwrap())
    });
    assert_eq!(decoded.unwrap(), "original finite JSON");
    let demand = usage.total_allocated_bytes();
    assert!(demand > 0);
    let pool = AllocationBudget::new(
        literal
            .len()
            .checked_add(DecodeBudgetContext::allocation_layout().size())
            .unwrap(),
    );
    let mut source = ChargedBuffer::new(literal.len(), &pool).unwrap();
    source.append(literal).unwrap();
    let source_pointer = source.as_slice().as_ptr();
    let source_charge = pool.reserved_bytes();
    let context =
        DecodeBudgetContext::try_new_owned(limits(demand.checked_mul(2).unwrap()), &pool).unwrap();
    let reserved = pool.reserved_bytes();
    let input = std::str::from_utf8(source.as_slice()).unwrap();
    let refused = context.with(|| {
        norito::with_decode_limits_scope(limits(0), || {
            classify_decode_attempt(|| {
                let original = norito::json::from_json::<String>(input).unwrap_err();
                assert!(matches!(
                    &original,
                    norito::json::Error::ScopedDecodeResource(_)
                ));
                Ok::<_, norito::Error>(super::json_decode_attempt_error(
                    original,
                    std::convert::identity,
                ))
            })
            .unwrap()
        })
    });
    assert!(
        matches!(&refused, ExecutionAttemptError::Deferred(reason)
                if reason.reason() == ExecutionDeferral::ActiveMemoryCapacity && reason.allocation_refusal().is_none()),
        "original scoped JSON refusal must retain its existing local attempt: {refused:?}"
    );
    assert_eq!(pool.reserved_bytes(), reserved);
    assert_eq!(source.as_slice().as_ptr(), source_pointer);
    let before_retry = context.consumed_allocated_bytes();
    assert!(before_retry > 0 && before_retry <= u64::try_from(demand).unwrap());
    let retry = context
        .with(|| norito::json::from_json::<String>(input))
        .unwrap();
    assert_eq!(retry, "original finite JSON");
    assert_eq!(
        context.consumed_allocated_bytes() - before_retry,
        u64::try_from(demand).unwrap()
    );
    drop(retry);
    assert_eq!(source.as_slice().as_ptr(), source_pointer);
    let malformed = context.with(|| {
        classify_decode_attempt(|| {
            let error = norito::json::from_json::<String>("[broken").unwrap_err();
            Ok::<_, norito::Error>(super::json_decode_attempt_error(
                error,
                std::convert::identity,
            ))
        })
        .unwrap()
    });
    assert!(
        matches!(malformed, ExecutionAttemptError::Rejected(error) if !error.is_decode_resource_limit())
    );
    // Intrinsic structural rejection happens in allocation-free preflight. A
    // narrow local allocation quota is not a substitute for an over-depth input.
    let depth_limit = norito::json::MAX_JSON_VALUE_NESTING_DEPTH;
    let over_depth = format!("{}null{}", "[".repeat(depth_limit), "]".repeat(depth_limit));
    let before_intrinsic = context.consumed_allocated_bytes();
    let intrinsic = context.with(|| {
        classify_decode_attempt(|| {
            let error = norito::json::from_json::<norito::json::Value>(&over_depth).unwrap_err();
            Ok::<_, norito::Error>(super::json_decode_attempt_error(
                error,
                std::convert::identity,
            ))
        })
        .unwrap()
    });
    assert!(matches!(
        intrinsic,
        ExecutionAttemptError::Rejected(norito::json::Error::NestingDepthExceeded {
            depth,
            limit,
            context: "JSON value",
        }) if depth == depth_limit + 1 && limit == depth_limit
    ));
    assert_eq!(context.consumed_allocated_bytes(), before_intrinsic);
    drop(refused);
    drop(context);
    assert_eq!(pool.reserved_bytes(), source_charge);
    drop(source);
    assert_eq!(pool.reserved_bytes(), 0);
}

#[test]
fn json_stale_scoped_refusal_keeps_its_original_tag_without_retry_authority() {
    use iroha_allocation::{AllocationBudget, ChargedBuffer};
    use norito::core::{DecodeBudgetContext, classify_decode_attempt};
    let literal = b"\"saved original JSON\"";
    let pool = AllocationBudget::new(
        literal
            .len()
            .checked_add(DecodeBudgetContext::allocation_layout().size())
            .unwrap(),
    );
    let mut source = ChargedBuffer::new(literal.len(), &pool).unwrap();
    source.append(literal).unwrap();
    let pointer = source.as_slice().as_ptr();
    let context = DecodeBudgetContext::try_new_owned(
        norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, 32),
        &pool,
    )
    .unwrap();
    let input = std::str::from_utf8(source.as_slice()).unwrap();
    let saved = context.with(|| {
        classify_decode_attempt(|| {
            Ok::<_, norito::Error>(norito::json::from_json::<String>(input).unwrap_err())
        })
        .unwrap()
    });
    let norito::json::Error::ScopedDecodeResource(tag) = &saved else {
        panic!("real saved JSON refusal must retain its original private tag: {saved:?}");
    };
    let tag = tag.clone();
    let rejected = context.with(|| {
        classify_decode_attempt(|| {
            // Same original counter owner and unchanged zero quota. A fresh local
            // refusal cannot authorize the saved sibling observer's error.
            let fresh = norito::json::from_json::<String>(input).unwrap_err();
            assert!(matches!(
                fresh,
                norito::json::Error::ScopedDecodeResource(_)
            ));
            Ok::<_, norito::Error>(super::json_decode_attempt_error(
                saved,
                std::convert::identity,
            ))
        })
        .unwrap()
    });
    let ExecutionAttemptError::Rejected(norito::json::Error::ScopedDecodeResource(returned)) =
        rejected
    else {
        panic!("saved JSON scope must remain its original completed error");
    };
    assert_eq!(returned, tag);
    assert_eq!(source.as_slice().as_ptr(), pointer);
    drop(returned);
    drop(tag);
    drop(context);
    assert_eq!(pool.reserved_bytes(), literal.len());
    drop(source);
    assert_eq!(pool.reserved_bytes(), 0);
}

#[test]
fn instruction_bridges_keep_original_refusal_without_discarded_diagnostic_allocations() {
    use iroha_data_model::isi::error::InstructionExecutionError;

    let state = crate::state::State::new_for_testing(
        crate::state::World::default(),
        crate::kura::Kura::blank_kura_for_testing(),
        crate::query::store::LiveQueryStore::start_test(),
    );
    let budget = iroha_allocation::AllocationBudget::new(8);
    let occupied = budget.try_reserve_bytes(8).unwrap();
    let original = budget.try_reserve_bytes(1).unwrap_err();
    for world_bridge in [true, false] {
        let mut block = state.block(iroha_data_model::block::BlockHeader::new(
            std::num::NonZeroU64::MIN,
            None,
            None,
            0,
            0,
        ));
        let mut transaction = block.transaction();
        assert!(!transaction.is_execution_deferred());
        for first in [true, false] {
            let reason = if first {
                original.clone().into()
            } else {
                ExecutionDeferral::AllocationUnavailable.into()
            };
            let mut returned = None;
            let allocations = crate::test_allocations::allocations_during(|| {
                let attempt = ExecutionAttemptError::Deferred(reason);
                returned = Some(if world_bridge {
                    transaction
                        .world
                        .attempt_error_to_instruction_error(attempt)
                } else {
                    transaction.attempt_error_to_instruction_error(attempt)
                });
            });
            assert_eq!(
                allocations, 1,
                "instruction bridge must allocate only its returned diagnostic, without a discarded ValidationFail"
            );
            let InstructionExecutionError::InvariantViolation(message) =
                returned.expect("same returned instruction diagnostic")
            else {
                panic!("local bridge diagnostic shape changed");
            };
            assert_eq!(
                message.as_ref(),
                if world_bridge {
                    "local execution attempt did not complete"
                } else {
                    "local instruction read did not complete"
                }
            );
            let retained = transaction.borrow_execution_deferral().unwrap();
            assert_eq!(retained.reason(), ExecutionDeferral::ActiveMemoryCapacity);
            assert_eq!(retained.allocation_refusal(), Some(&original));
            assert_eq!(budget.reserved_bytes(), 8);
        }
    }
    drop(occupied);
    assert!(budget.try_reserve_bytes(1).is_ok());
}

// B10: a JSON frame that breaks its own limits is the same verdict on every node.
#[test]
fn json_limit_of_a_retired_nested_decode_is_a_verdict_not_a_deferral() {
    use iroha_data_model::prelude::InstructionBox;
    let (literal, resource) = super::forged_instruction::self_limited_instruction_json();
    let parse = || norito::json::from_str::<InstructionBox>(&literal).unwrap_err();
    // Outside every scope the error is the frame's own limit. The rule this replaces deferred
    // it, so every node would retry the block that carries it forever. B13: the nested decoder
    // ran under its own observer, so the limit keeps that retired scope.
    let error = parse();
    assert!(
        matches!(&error, norito::json::Error::ScopedDecodeResource(_)),
        "{error:?}"
    );
    let ExecutionAttemptError::Rejected(rejected) =
        super::json_decode_attempt_error(error, std::convert::identity)
    else {
        panic!("a retired nested limit was deferred");
    };
    assert_eq!(
        rejected.into_core_error().decode_resource_error(),
        Some(resource)
    );
    // Under an observer the nested limit is a protocol layer of the attempt: still a verdict.
    let observed = norito::core::classify_decode_attempt(|| {
        Ok::<_, norito::Error>(super::json_decode_attempt_error(
            parse(),
            std::convert::identity,
        ))
    })
    .unwrap();
    // The verdict carries the frame's own limit, not some other cause or ceiling.
    let ExecutionAttemptError::Rejected(observed) = observed else {
        panic!("an observer adopted a completed refusal: {observed:?}");
    };
    assert_eq!(
        observed.into_core_error().decode_resource_error(),
        Some(resource)
    );
    // A live enclosing scope with other ceilings does not adopt the retired nested limit.
    let unrelated = norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, usize::MAX, 64);
    let enclosed = norito::with_decode_limits_scope(unrelated, || {
        super::json_decode_attempt_error(parse(), std::convert::identity)
    });
    let ExecutionAttemptError::Rejected(enclosed) = enclosed else {
        panic!("an unrelated live scope adopted a completed refusal: {enclosed:?}");
    };
    assert_eq!(
        enclosed.into_core_error().decode_resource_error(),
        Some(resource)
    );
    // B13: nor does a live caller scope whose ceiling equals the nested limit. Before B13 the
    // nested refusal came back plain and any layer with the same ceiling claimed it, so a node
    // whose local scope happened to match deferred while the others rejected.
    let at = |limit: u64| usize::try_from(limit).unwrap();
    let max = usize::MAX;
    let coincident = match resource {
        norito::core::DecodeResourceError::SequenceLengthExceeded { limit, .. } => {
            norito::DecodeLimits::new(at(limit), max, max, max, 64)
        }
        norito::core::DecodeResourceError::FieldLengthExceeded { limit, .. } => {
            norito::DecodeLimits::new(max, at(limit), max, max, 64)
        }
        norito::core::DecodeResourceError::TotalElementsExceeded { limit, .. } => {
            norito::DecodeLimits::new(max, max, at(limit), max, 64)
        }
        norito::core::DecodeResourceError::TotalAllocationExceeded { limit, .. } => {
            norito::DecodeLimits::new(max, max, max, at(limit), 64)
        }
        other => panic!("not a frame-derived limit: {other:?}"),
    };
    let error = parse();
    let coincided = norito::with_decode_limits_scope(coincident, || {
        super::json_decode_attempt_error(error, std::convert::identity)
    });
    let ExecutionAttemptError::Rejected(coincided) = coincided else {
        panic!("a coincident caller ceiling adopted a completed refusal: {coincided:?}");
    };
    assert_eq!(
        coincided.into_core_error().decode_resource_error(),
        Some(resource)
    );
    // A limit without recorded fields (checked overflow) is completed as well.
    assert!(matches!(
        super::json_decode_attempt_error(
            norito::json::Error::DecodeResourceLimit,
            std::convert::identity
        ),
        ExecutionAttemptError::Rejected(norito::json::Error::DecodeResourceLimit)
    ));
}

// Positive control: a refusal by a scope that is still live, or by the allocator, defers.
#[test]
fn json_refusal_of_a_live_local_scope_or_the_allocator_still_defers() {
    use iroha_data_model::prelude::{InstructionBox, Level, Log};
    let mut literal = String::new();
    norito::json::write_canonical_base64_json(
        &InstructionBox::from(Log::new(Level::INFO, "a".repeat(48))),
        &mut literal,
    );
    let parse = || norito::json::from_str::<InstructionBox>(&literal);
    assert!(parse().is_ok());
    let zero = norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, 64);
    // The node-local zero-allocation scope encloses both the parse and its classification.
    let local = norito::with_decode_limits_scope(zero, || {
        super::json_decode_attempt_error(parse().unwrap_err(), std::convert::identity)
    });
    assert!(
        matches!(&local, ExecutionAttemptError::Deferred(reason)
            if reason.reason() == ExecutionDeferral::ActiveMemoryCapacity),
        "{local:?}"
    );
    // The same refusal classified after its scope retired names no live ceiling: callers
    // classify inside the scope that produced it.
    let retired = norito::with_decode_limits_scope(zero, || parse().unwrap_err());
    assert!(matches!(
        super::json_decode_attempt_error(retired, std::convert::identity),
        ExecutionAttemptError::Rejected(norito::json::Error::DecodeResource(_))
    ));
    for allocator in [
        norito::json::Error::AllocationFailed,
        norito::json::Error::DecodeResource(norito::core::DecodeResourceError::AllocationFailed {
            bytes: 64,
        }),
    ] {
        assert!(matches!(
            super::json_decode_attempt_error(allocator, std::convert::identity),
            ExecutionAttemptError::Deferred(reason)
                if reason.reason() == ExecutionDeferral::AllocationUnavailable
        ));
    }
    // Retry after relief: the same bytes decode.
    assert!(parse().is_ok());
}

// B10 (review F1): Norito checks the configured archive cap before it knows that the declared
// payload exists, so a short frame can declare any length. Deferring that refusal would let one
// literal stall every node that runs the same cap (the default included); it stays a completed
// error, and a node with a wider cap completes a length mismatch.
#[test]
fn json_frame_declaring_a_length_above_the_archive_cap_is_a_verdict() {
    use base64::Engine as _;
    use iroha_data_model::prelude::{InstructionBox, Level, Log};
    let mut frame =
        norito::encode_canonical(&InstructionBox::from(Log::new(Level::INFO, "a".to_owned())))
            .expect("canonical instruction frame");
    let cap = norito::core::max_archive_len();
    let declared = cap.checked_add(1).expect("a finite configured archive cap");
    frame[23..31].copy_from_slice(&declared.to_le_bytes());
    let literal = format!(
        "\"{}\"",
        base64::engine::general_purpose::STANDARD.encode(&frame)
    );
    let parse = || norito::json::from_str::<InstructionBox>(&literal).unwrap_err();
    let error = parse();
    assert!(
        matches!(
            &error,
            norito::json::Error::DecodeResource(
                norito::core::DecodeResourceError::ArchiveLengthExceeded { length, limit }
            ) if *length == declared && *limit == cap
        ),
        "{error:?}"
    );
    let resource = norito::core::DecodeResourceError::ArchiveLengthExceeded {
        length: declared,
        limit: cap,
    };
    assert!(matches!(
        super::json_decode_attempt_error(error, std::convert::identity),
        ExecutionAttemptError::Rejected(norito::json::Error::DecodeResource(found))
            if found == resource
    ));
    let observed = norito::core::classify_decode_attempt(|| {
        Ok::<_, norito::Error>(super::json_decode_attempt_error(
            parse(),
            std::convert::identity,
        ))
    })
    .unwrap();
    // The verdict carries this node's archive cap refusal, not some other cause or ceiling.
    let ExecutionAttemptError::Rejected(observed) = observed else {
        panic!("an observer adopted a completed refusal: {observed:?}");
    };
    assert_eq!(
        observed.into_core_error().decode_resource_error(),
        Some(resource)
    );
    let unrelated = norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, usize::MAX, 64);
    let enclosed = norito::with_decode_limits_scope(unrelated, || {
        super::json_decode_attempt_error(parse(), std::convert::identity)
    });
    let ExecutionAttemptError::Rejected(enclosed) = enclosed else {
        panic!("an unrelated live scope adopted a completed refusal: {enclosed:?}");
    };
    assert_eq!(
        enclosed.into_core_error().decode_resource_error(),
        Some(resource)
    );
}

// B10 (review F7): account-address refusals use the one rule. The allocator now defers as
// `AllocationUnavailable` (it was `ActiveMemoryCapacity`), a live scope's limit as
// `ActiveMemoryCapacity`, and checked overflow or a retired limit is no deferral.
#[test]
fn account_address_refusal_follows_the_norito_rule() {
    use iroha_data_model::account::address::AccountAddressError;
    let reason = |error| super::account_address_refusal(error).map(|deferred| deferred.reason());
    assert_eq!(
        reason(AccountAddressError::DecodeResource(
            norito::core::DecodeResourceError::AllocationFailed { bytes: 32 }
        )),
        Some(ExecutionDeferral::AllocationUnavailable)
    );
    assert_eq!(reason(AccountAddressError::DecodeResourceLimit), None);
    let limit = norito::core::DecodeResourceError::TotalAllocationExceeded {
        attempted: 1,
        limit: 0,
    };
    assert_eq!(reason(AccountAddressError::DecodeResource(limit)), None);
    let zero = norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, 64);
    assert_eq!(
        norito::with_decode_limits_scope(zero, || reason(AccountAddressError::DecodeResource(
            limit
        ))),
        Some(ExecutionDeferral::ActiveMemoryCapacity)
    );
    assert_eq!(reason(AccountAddressError::UnsupportedAddressFormat), None);
}

// B10 (review F1, rulings 16 and 17): one frame literal under two fixed configured archive caps.
// The frame declares one byte more than the narrow cap and carries almost none of it, so the
// narrow node completes `ArchiveLengthExceeded` and the wide node the length mismatch. Each
// edited caller gets the errors these bytes produce: the grant reader parses them itself; the
// trigger-argument, SNS, literal and pattern handlers are the functions production calls (their
// production inputs cannot reach the cap; see the B10 message). No caller defers on either cap,
// and the grant, literal and pattern answers are identical. A caller reverted to the rule before
// B10 defers on the narrow cap only, which the first assertion reports by caller.
#[test]
fn two_archive_ceilings_complete_a_short_frame_without_deferral() {
    const EXACT: &str =
        "execution_attempt::tests::two_archive_ceilings_complete_a_short_frame_without_deferral";
    // The configured cap is process-wide: only an isolated child of this harness changes it.
    if crate::unit_test_support::run_in_isolated_harness(EXACT) {
        return;
    }
    use base64::Engine as _;
    use iroha_data_model::{
        ValidationFail,
        account::address::AccountAddressError,
        permission::Permission,
        prelude::{InstructionBox, Level, Log},
    };
    // The default configured cap, and a node that configured twice as much.
    const NARROW: u64 = 64 << 20;
    const WIDE: u64 = 128 << 20;
    let declared = NARROW + 1;
    let mut frame =
        norito::encode_canonical(&InstructionBox::from(Log::new(Level::INFO, "a".to_owned())))
            .expect("canonical instruction frame");
    frame[23..31].copy_from_slice(&declared.to_le_bytes());
    let literal = format!(
        "\"{}\"",
        base64::engine::general_purpose::STANDARD.encode(&frame)
    );
    let permission = Permission::new(
        "B10TwoCeilings".to_owned(),
        literal
            .parse::<iroha_primitives::json::Json>()
            .expect("a JSON string"),
    );
    // Per caller: the verdict class, then the value it commits.
    let at = |cap: u64| {
        norito::core::set_max_archive_len(cap);
        let parse = || norito::json::from_str::<InstructionBox>(&literal).unwrap_err();
        // The address decoder's mapping of a Norito error that is not JSON
        // (`AccountAddressError::from_decode_error`'s last arm).
        let address = || {
            parse().into_core_error().decode_resource_error().map_or(
                AccountAddressError::InvalidPublicKey,
                AccountAddressError::DecodeResource,
            )
        };
        let grant = format!(
            "{:?}",
            crate::executor::read_permission_payload::<InstructionBox>(&permission)
        );
        let trigger = match crate::state::trigger_args_json_refusal(parse()) {
            ExecutionAttemptError::Rejected(fail) => (
                "rejected",
                norito::encode_canonical(&fail).expect("encodable rejection"),
            ),
            ExecutionAttemptError::Deferred(reason) => ("deferred", format!("{reason:?}").into()),
        };
        let sns = match crate::alias::alias_permission_json_refusal(parse()) {
            crate::sns::SnsError::Internal(text) => ("internal", text),
            other => ("other", format!("{other:?}")),
        };
        let alias_path = format!("{:?}", crate::block::account_literal_refusal(address()));
        let pattern = format!("{:?}", crate::queue::account_pattern_refusal(address()));
        (parse(), grant, trigger, sns, alias_path, pattern)
    };
    let before = norito::core::max_archive_len();
    let narrow = at(NARROW);
    let wide = at(WIDE);
    norito::core::set_max_archive_len(before);
    let callers = [
        ("executor read_permission_payload", narrow.1 == wide.1),
        ("state trigger_args_json_refusal", narrow.2.0 == wide.2.0),
        (
            "alias alias_permission_json_refusal",
            narrow.3.0 == wide.3.0,
        ),
        ("block account_literal_refusal", narrow.4 == wide.4),
        ("router account_pattern_refusal", narrow.5 == wide.5),
    ];
    let split: Vec<_> = callers
        .iter()
        .filter(|(_, same)| !same)
        .map(|(caller, _)| *caller)
        .collect();
    assert!(
        split.is_empty(),
        "the verdict depends on the configured cap at {split:?}\nnarrow: {narrow:?}\nwide: {wide:?}"
    );
    // The answers themselves: no grant, the alias form, no match.
    assert_eq!(narrow.1, "Ok(None)");
    assert_eq!(narrow.4, "Ok(())");
    assert_eq!(narrow.5, "Ok(false)");
    assert_eq!((narrow.2.0, narrow.3.0), ("rejected", "internal"));
    // The two errors the frame produces.
    let narrow_text = format!("archive length {declared} exceeds limit {NARROW}");
    assert!(matches!(
        &narrow.0,
        norito::json::Error::DecodeResource(
            norito::core::DecodeResourceError::ArchiveLengthExceeded { length, limit }
        ) if *length == declared && *limit == NARROW
    ));
    assert_eq!(narrow.0.to_string(), narrow_text);
    assert!(matches!(&wide.0, norito::json::Error::Message(text) if text == "length mismatch"));
    // TODO(B16): the completed internal texts still name the narrow node's cap. Norito checks
    // that cap before the payload's existence; once it checks existence first, both caps report
    // the length mismatch and these pins change to one value.
    let internal = |text: &str| {
        norito::encode_canonical(&ValidationFail::InternalError(text.to_owned()))
            .expect("encodable rejection")
    };
    assert_eq!(narrow.2.1, internal(&narrow_text));
    assert_eq!(wide.2.1, internal("length mismatch"));
    assert_eq!(
        narrow.3.1,
        format!("exact alias permission cannot be encoded: {narrow_text}")
    );
    assert_eq!(
        wide.3.1,
        "exact alias permission cannot be encoded: length mismatch"
    );
}
