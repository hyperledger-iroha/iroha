//! One-shot subscription updates bound to the exact NFT after revision removal.
//!
//! The by-call trigger checks the owner, usage, invoice and other metadata in the
//! same invocation that queues the write. An intervening callback therefore
//! invalidates the signed draft even when it preserved the owner's revision.

use iroha_crypto::Hash;
use iroha_data_model::{
    events::execute_trigger::ExecuteTriggerEventFilter,
    nft::Nft,
    query::{
        ErasedIterQuery, QueryBox, QueryOutput, QueryOutputBatchBox, QueryOutputBatchBoxTuple,
        QueryRequest, QueryResponse, QueryWithParams,
        dsl::{IntoPredicate, PredicateBuilder, SelectorTuple},
        nft::prelude::FindNftsByAccountId,
        parameters::QueryParams,
    },
    subscription::{SUBSCRIPTION_METADATA_KEY, SubscriptionState},
    transaction::{Executable, IvmBytecode},
    trigger::{
        Trigger, TriggerId,
        action::{Action, Repeats},
    },
};
use iroha_model_base::name::Name;
use iroha_primitives::json::Json;
use ivm_abi::{
    codec::decode_canonical_norito,
    encoding::wide::{encode_branch, encode_halt, encode_literal, encode_scall},
    instruction::wide::{control::BNE, memory::LDLIT},
    pointer_abi::PointerType,
    syscalls::{
        SYSCALL_ABORT, SYSCALL_NFT_SET_METADATA, SYSCALL_QUERY_EXECUTE_NORITO, SYSCALL_TLV_EQ,
    },
};

use super::{
    SubscriptionRevision,
    program::{encode, literal, payloads},
};

const TYPES: [PointerType; 5] = [
    PointerType::NoritoBytes,
    PointerType::NoritoBytes,
    PointerType::NftId,
    PointerType::Name,
    PointerType::Json,
];

// Compare the complete query response before loading any write arguments.
// TLV_EQ returns 1 on equality. Only then may the branch skip ABORT.
const UPDATE: [u32; 11] = [
    encode_literal(LDLIT, 10, 0),
    encode_scall(SYSCALL_QUERY_EXECUTE_NORITO),
    encode_literal(LDLIT, 11, 1),
    encode_scall(SYSCALL_TLV_EQ),
    encode_branch(BNE, 10, 0, 2),
    encode_scall(SYSCALL_ABORT),
    encode_literal(LDLIT, 10, 2),
    encode_literal(LDLIT, 11, 3),
    encode_literal(LDLIT, 12, 4),
    encode_scall(SYSCALL_NFT_SET_METADATA),
    encode_halt(),
];

fn program(expected: &Nft, key: &Name, resulting: &SubscriptionState) -> Option<Vec<u8>> {
    // Use the same account-scoped iterator as Core. Neither an empty
    // result nor an extra row or continuation is a matching observation.
    let query: QueryBox<_> = Box::new(ErasedIterQuery::<Nft>::new(
        PredicateBuilder::default()
            .equals("id", expected.id.to_string())
            .into_predicate(),
        SelectorTuple::default(),
        norito::codec::Encode::encode(&FindNftsByAccountId::new(expected.owned_by.clone())),
    ));
    let request = QueryRequest::Start(QueryWithParams::new(&query, QueryParams::default()).ok()?);
    let response = QueryResponse::Iterable(QueryOutput::new(
        QueryOutputBatchBoxTuple::from_batch(QueryOutputBatchBox::Nft(vec![expected.clone()])),
        0,
        None,
    ));
    let updated = Json::try_new(resulting.clone()).ok()?;
    let literals = [
        literal(TYPES[0], &request)?,
        literal(TYPES[1], &response)?,
        literal(TYPES[2], &expected.id)?,
        literal(TYPES[3], key)?,
        literal(TYPES[4], &updated)?,
    ];
    encode(literals, &UPDATE)
}

/// Build the exact one-shot guard for an owner action.
///
/// Supply the complete NFT as it should appear immediately after removing the
/// signed revision key. The action may change scheduling and status but never
/// transfer the subscription, replace its plan or discard accrued usage.
/// Returns `None` for inconsistent state or an unencodable program.
#[must_use]
pub fn build(expected: &Nft, resulting: &SubscriptionState) -> Option<Trigger> {
    let key: Name = SUBSCRIPTION_METADATA_KEY.parse().ok()?;
    let current = expected
        .content
        .get(&key)?
        .try_into_any_norito::<SubscriptionState>()
        .ok()?;
    if expected
        .content
        .iter()
        .any(|(name, _)| SubscriptionRevision::reserved(name))
        || current.subscriber != expected.owned_by
        || current.subscriber != resulting.subscriber
        || current.provider != resulting.provider
        || current.plan_id != resulting.plan_id
        || current.billing_trigger_id != resulting.billing_trigger_id
        || current.usage_accumulated != resulting.usage_accumulated
    {
        return None;
    }
    let bytes = program(expected, &key, resulting)?;
    let id: TriggerId = format!("sub_guard_{}", Hash::new(&bytes)).parse().ok()?;
    let action = Action::new(
        Executable::Ivm(IvmBytecode::from_compiled(bytes)),
        Repeats::Exactly(1),
        expected.owned_by.clone(),
        ExecuteTriggerEventFilter::new()
            .for_trigger(id.clone())
            .under_authority(expected.owned_by.clone()),
    )
    .ok()?;
    Some(Trigger::new(id, action))
}

/// Authenticate a guard's exact program, owner, filter and execution policy.
///
/// Returns the derived trigger ID, expected NFT after revision removal and
/// proposed subscription. Callers must check the registration and invocation
/// IDs against this ID and bind both states to the requested action.
#[must_use]
pub fn inspect(action: &Action) -> Option<(TriggerId, Nft, SubscriptionState)> {
    let Executable::Ivm(program) = action.executable() else {
        return None;
    };
    let values = payloads(program.as_ref(), &TYPES)?;
    let QueryResponse::Iterable(page) = decode_canonical_norito(values[1]).ok()? else {
        return None;
    };
    let [QueryOutputBatchBox::Nft(rows)] = page.batch.columns() else {
        return None;
    };
    let [expected] = rows.as_slice() else {
        return None;
    };
    let resulting = decode_canonical_norito::<Json>(values[4])
        .ok()?
        .try_into_any_norito::<SubscriptionState>()
        .ok()?;
    // Rebuilding covers all literal bytes, the unique query, its pagination,
    // target NFT and key, header, padding, branch destination and every opcode.
    let canonical = build(expected, &resulting)?;
    if canonical.action() != action {
        return None;
    }
    Some((canonical.id().clone(), expected.clone(), resulting))
}

/// Check a requested owner operation against both sides of an inspected write.
/// The caller must separately bind the actual trigger and revision instructions.
#[must_use]
pub fn permits(
    expected: &Nft,
    was_paused: bool,
    action: &str,
    resulting: &SubscriptionState,
) -> bool {
    use iroha_data_model::subscription::{
        SUBSCRIPTION_INVOICE_METADATA_KEY, SubscriptionInvoice, SubscriptionInvoiceStatus,
        SubscriptionStatus::{Active, Canceled, PastDue, Paused},
    };

    let Some(mut row) = expected
        .content
        .get(SUBSCRIPTION_METADATA_KEY)
        .and_then(|value| value.try_into_any_norito::<SubscriptionState>().ok())
    else {
        return false;
    };
    if was_paused != (row.status == Paused) {
        return false;
    }
    if matches!(action, "pause" | "resume" | "charge-now")
        && (row.failure_count != 0
            || expected
                .content
                .get(SUBSCRIPTION_INVOICE_METADATA_KEY)
                .is_some_and(|value| {
                    !value
                        .try_into_any_norito::<SubscriptionInvoice>()
                        .is_ok_and(|invoice| {
                            invoice.status == SubscriptionInvoiceStatus::Paid
                                && invoice.subscription_nft_id == expected.id
                        })
                }))
    {
        return false;
    }
    match action {
        "pause" if row.status == Active => row.status = Paused,
        "resume"
            if row.status == Paused
                && resulting.current_period_start_ms < resulting.current_period_end_ms
                && resulting.current_period_start_ms <= resulting.next_charge_ms =>
        {
            row.status = Active;
            row.current_period_start_ms = resulting.current_period_start_ms;
            row.current_period_end_ms = resulting.current_period_end_ms;
            row.next_charge_ms = resulting.next_charge_ms;
        }
        "charge-now" if row.status == Active => row.next_charge_ms = resulting.next_charge_ms,
        "cancel" if resulting.status == Canceled => {
            row.status = Canceled;
            row.cancel_at_period_end = false;
            row.cancel_at_ms = None;
        }
        "cancel" if matches!(row.status, Active | PastDue) => {
            row.cancel_at_period_end = true;
            row.cancel_at_ms = Some(row.current_period_end_ms);
        }
        "keep" if row.cancel_at_period_end && matches!(row.status, Active | PastDue) => {
            row.cancel_at_period_end = false;
            row.cancel_at_ms = None;
        }
        _ => return false,
    }
    row == *resulting
}

#[cfg(test)]
mod tests {
    use iroha_crypto::{Algorithm, KeyPair};
    use iroha_data_model::{
        Registrable,
        account::AccountId,
        asset::AssetDefinitionId,
        subscription::{
            SUBSCRIPTION_INVOICE_METADATA_KEY, SubscriptionInvoice, SubscriptionInvoiceStatus,
            SubscriptionStatus,
        },
    };
    use iroha_model_base::{domain::DomainId, metadata::Metadata};
    use iroha_primitives::numeric::Quantity;
    use ivm_abi::metadata::ProgramMetadata;

    use super::*;

    fn account(seed: u8) -> AccountId {
        let pair = KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519).unwrap();
        AccountId::new(pair.public_key().clone())
    }

    fn fixture() -> (Nft, SubscriptionState) {
        let owner = account(11);
        let mut row = SubscriptionState {
            plan_id: AssetDefinitionId::derive_from_components(
                DomainId::try_new("subscriptions", "universal").unwrap(),
                "plan".parse().unwrap(),
            ),
            provider: account(12),
            subscriber: owner.clone(),
            status: SubscriptionStatus::Active,
            current_period_start_ms: 1_000,
            current_period_end_ms: 2_000,
            next_charge_ms: 2_000,
            cancel_at_period_end: false,
            cancel_at_ms: None,
            failure_count: 0,
            usage_accumulated: std::collections::BTreeMap::new(),
            billing_trigger_id: "bill".parse().unwrap(),
        };
        let mut content = Metadata::default();
        content.insert(
            SUBSCRIPTION_METADATA_KEY.parse().unwrap(),
            Json::new(row.clone()),
        );
        let expected =
            Nft::new("contract$subscriptions.universal".parse().unwrap(), content).build(&owner);
        row.status = SubscriptionStatus::Paused;
        (expected, row)
    }

    #[test]
    fn owner_resume_checks_period_bounds_and_allows_late_arrears() {
        let (mut expected, pause) = fixture();
        expected.content.insert(
            SUBSCRIPTION_METADATA_KEY.parse().unwrap(),
            Json::new(pause.clone()),
        );
        let mut resume = pause;
        resume.status = SubscriptionStatus::Active;
        for (start, end, charge, valid) in [
            (1_000, 2_000, 1_000, true),
            (1_000, 2_000, 2_050, true),
            (1_000, 1_000, 2_000, false),
            (2_000, 1_000, 2_000, false),
            (1_000, 2_000, 999, false),
        ] {
            resume.current_period_start_ms = start;
            resume.current_period_end_ms = end;
            resume.next_charge_ms = charge;
            assert_eq!(permits(&expected, true, "resume", &resume), valid);
        }
    }

    #[test]
    fn owner_guard_round_trips_the_complete_snapshot_and_the_requested_write() {
        let (expected, pause) = fixture();
        let trigger = build(&expected, &pause).unwrap();
        let (id, before, updated) = inspect(trigger.action()).unwrap();
        assert_eq!(&id, trigger.id());
        assert_eq!(before.id, expected.id);
        assert_eq!(before.owned_by, expected.owned_by);
        assert_eq!(before.content, expected.content);
        assert_eq!(updated, pause);
        assert_eq!(trigger.action().authority(), &expected.owned_by);
        assert_eq!(trigger.action().repeats(), Repeats::Exactly(1));
        assert_eq!(build(&before, &updated).unwrap().action(), trigger.action());
    }

    #[test]
    fn owner_guard_changes_when_usage_or_invoice_changes_without_owner_action() {
        let (mut expected, mut pause) = fixture();
        let first = build(&expected, &pause).unwrap();
        let invoice = SubscriptionInvoice {
            subscription_nft_id: expected.id.clone(),
            period_start_ms: 1_000,
            period_end_ms: 2_000,
            attempted_at_ms: 2_001,
            amount: Quantity::from(25_u32),
            asset_definition: pause.plan_id.clone(),
            status: SubscriptionInvoiceStatus::Paid,
            tx_hash: None,
        };
        expected.content.insert(
            SUBSCRIPTION_INVOICE_METADATA_KEY.parse().unwrap(),
            Json::new(invoice),
        );
        assert!(permits(&expected, false, "pause", &pause));
        let mut other = expected.clone();
        other.id = "different$subscriptions.universal".parse().unwrap();
        assert!(!permits(&other, false, "pause", &pause));
        let billed = build(&expected, &pause).unwrap();
        assert_ne!(first.id(), billed.id());
        let key: Name = SUBSCRIPTION_METADATA_KEY.parse().unwrap();
        let mut current = expected
            .content
            .get(&key)
            .unwrap()
            .try_into_any_norito::<SubscriptionState>()
            .unwrap();
        current
            .usage_accumulated
            .insert("minutes".parse().unwrap(), Quantity::from(8_u32));
        pause
            .usage_accumulated
            .clone_from(&current.usage_accumulated);
        expected.content.insert(key, Json::new(current));
        let metered = build(&expected, &pause).unwrap();
        assert_ne!(metered.id(), billed.id());
        let (_, snapshot, updated) = inspect(metered.action()).unwrap();
        assert_eq!(snapshot.content, expected.content);
        assert_eq!(updated.usage_accumulated, pause.usage_accumulated);
    }

    #[test]
    fn owner_guard_refuses_revisions_and_mismatched_parties_or_usage() {
        let (expected, pause) = fixture();
        for name in [
            "subscription_live_0",
            "subscription_pause_01",
            "subscription_live_bad",
        ] {
            let mut pending = expected.clone();
            pending
                .content
                .insert(name.parse().unwrap(), Json::new(true));
            assert!(build(&pending, &pause).is_none());
        }
        let mut changed = expected.clone();
        changed.owned_by = pause.provider.clone();
        assert!(build(&changed, &pause).is_none());
        let mut changed = pause.clone();
        changed.provider = pause.subscriber.clone();
        assert!(build(&expected, &changed).is_none());
        let mut changed = pause.clone();
        changed.subscriber = pause.provider.clone();
        assert!(build(&expected, &changed).is_none());
        let mut changed = pause.clone();
        changed.plan_id = AssetDefinitionId::derive_from_components(
            DomainId::try_new("subscriptions", "universal").unwrap(),
            "replacement".parse().unwrap(),
        );
        assert!(build(&expected, &changed).is_none());
        let mut changed = pause.clone();
        changed.billing_trigger_id = "elsewhere".parse().unwrap();
        assert!(build(&expected, &changed).is_none());
        let mut changed = pause;
        changed
            .usage_accumulated
            .insert("minutes".parse().unwrap(), Quantity::from(9_u32));
        assert!(build(&expected, &changed).is_none());
    }

    #[test]
    fn inspector_rejects_altered_metadata_authority_filter_and_repeats() {
        let (expected, pause) = fixture();
        let trigger = build(&expected, &pause).unwrap();
        let action = trigger.action();
        let mut extra = Metadata::default();
        extra.insert("enabled".parse().unwrap(), Json::new(false));
        assert!(inspect(&action.clone().with_metadata(extra)).is_none());
        for (owner, id, count) in [
            (pause.provider.clone(), trigger.id().clone(), 1),
            (
                pause.subscriber.clone(),
                "sub_guard_unrelated".parse().unwrap(),
                1,
            ),
            (pause.subscriber.clone(), trigger.id().clone(), 2),
        ] {
            let changed = Action::new(
                action.executable().clone(),
                Repeats::Exactly(count),
                owner.clone(),
                ExecuteTriggerEventFilter::new()
                    .for_trigger(id)
                    .under_authority(owner),
            )
            .unwrap();
            assert!(inspect(&changed).is_none());
        }
    }

    #[test]
    fn inspector_rejects_malformed_tables_and_rehashed_program_substitutions() {
        let (expected, pause) = fixture();
        let bytes = program(
            &expected,
            &SUBSCRIPTION_METADATA_KEY.parse().unwrap(),
            &pause,
        )
        .unwrap();
        let section = ProgramMetadata::parse(&bytes)
            .unwrap()
            .literal_section
            .unwrap();
        let rejects = |altered: Vec<u8>| {
            let id: TriggerId = format!("sub_guard_{}", Hash::new(&altered))
                .parse()
                .unwrap();
            let action = Action::new(
                Executable::Ivm(IvmBytecode::from_compiled(altered)),
                Repeats::Exactly(1),
                expected.owned_by.clone(),
                ExecuteTriggerEventFilter::new()
                    .for_trigger(id)
                    .under_authority(expected.owned_by.clone()),
            )
            .unwrap();
            assert!(inspect(&action).is_none());
        };
        for end in [
            0,
            section.start,
            section.entries_start,
            section.data_end - 1,
            bytes.len() - 1,
        ] {
            rejects(bytes[..end].to_vec());
        }
        for at in [
            0,
            section.start + 4,
            section.entries_start,
            section.entries_start + 7,
            section.data_start + 3,
            section.data_end - 1,
            section.code_offset + 16,
        ] {
            let mut altered = bytes.clone();
            altered[at] ^= 1;
            rejects(altered);
        }
        let mut overflow = bytes.clone();
        overflow[section.entries_start + 8..section.entries_start + 15].fill(0xff);
        rejects(overflow);
        // Valid pointers and a freshly derived ID still cannot redirect the write.
        rejects(program(&expected, &"other".parse().unwrap(), &pause).unwrap());
        let mut trailing = bytes;
        trailing.extend_from_slice(&encode_halt().to_le_bytes());
        rejects(trailing);
    }
}
