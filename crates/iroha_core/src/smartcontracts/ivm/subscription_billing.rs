//! Fixed-price subscriptions with independent charge and retry clocks.
//!
//! The signed trigger identifies one occurrence. A retry changes the one-shot
//! wake time and failure ordinal, never the nominal charge or agreed terms.
//! Successful retries share the same settlement identity as the first attempt.

use std::num::NonZeroU64;

use iroha_crypto::Hash;
use iroha_data_model::{
    NetworkId,
    asset::AssetId,
    isi::{
        AtomicSettlementEscrows, AtomicSettlementMovement, AtomicSettlementMovements, SettleAtomic,
        settlement::SettlementId,
    },
    nft::NftId,
    runtime::definition::{DefinitionDescriptorV1, HostProfileDescriptorV1},
    subscription::{SubscriptionPlan, SubscriptionPricing, SubscriptionState},
    transaction::executable::IvmBytecode,
};
use iroha_model_base::metadata::Metadata;
use ivm::IvmProfileId;

use super::profile::{ResolvedIvmProfile, is_selected};
use crate::state::WorldReadOnly;

pub use iroha_data_model::subscription::fixed::{is_anchored, trigger_id};

pub(crate) const PROFILE: IvmProfileId = IvmProfileId::C10_SUBSCRIPTION_BILLING;

/// The immutable descriptor a root must publish and explicitly activate before use.
#[must_use]
pub fn definition() -> DefinitionDescriptorV1 {
    DefinitionDescriptorV1::HostProfile(HostProfileDescriptorV1 {
        abi_version: 1,
        abi_hash: PROFILE.abi_hash(),
        metering: ivm::gas::schedule_hash_for(PROFILE.engine()).into(),
    })
}

/// Whether this root selected the exact compiled profile. Execution also
/// checks the currently effective restrictions at the height of the call.
pub fn selected(world: &impl WorldReadOnly) -> bool {
    is_selected(world, ResolvedIvmProfile::of_id(PROFILE))
}

/// Generic subscription callbacks have no contract address. Only the global
/// root can run them. Check this before issuing a draft or storing a mandate.
///
/// # Errors
/// Rejects missing and private root scopes. A local decode refusal retains
/// its original retry owner and cannot decide the validity of a registration.
pub fn require_global_root(
    world: &impl WorldReadOnly,
) -> Result<(), crate::execution_attempt::ExecutionAttemptError<&'static str>> {
    use crate::execution_attempt::ExecutionAttemptError;
    use iroha_data_model::block::consensus::SumeragiRootScope;
    match crate::sumeragi::lanes::routing::read_routing_root_scope(world)
        .map_err(ExecutionAttemptError::Deferred)?
    {
        Some(SumeragiRootScope::Global) => Ok(()),
        _ => Err(ExecutionAttemptError::Rejected(
            "subscription billing requires a committed global root",
        )),
    }
}

/// The complete, non-contract billing callback with one charge instruction.
#[must_use]
pub fn executable() -> IvmBytecode {
    let mut code = ivm::ProgramMetadata::default().encode_for_profile(PROFILE, 0);
    code.extend_from_slice(&ivm::syscalls::SUBSCRIPTION_BILLING_CODE);
    IvmBytecode::from_compiled(code)
}

pub(crate) fn matches(world: &impl WorldReadOnly, bytes: &[u8]) -> bool {
    selected(world) && executable().as_ref() == bytes
}

/// The exclusive settlement-ID check rejects a second payment of the same
/// occurrence, including a stale trigger submitted after a funded retry.
pub(super) fn settlement(
    network: NetworkId,
    height: NonZeroU64,
    nft: &NftId,
    row: &SubscriptionState,
    plan: &SubscriptionPlan,
) -> Result<SettleAtomic, String> {
    let SubscriptionPricing::Fixed(pricing) = &plan.pricing else {
        return Err("fixed settlement requires a fixed price".into());
    };
    let mut input = b"iroha:subscription:fixed:receipt:v1".to_vec();
    input.extend_from_slice(
        Hash::new(norito::encode_canonical(nft).map_err(|e| e.to_string())?).as_ref(),
    );
    input.extend_from_slice(&row.next_charge_ms.to_be_bytes());
    let reference = format!("sub_{}", hex::encode(Hash::new(input).as_ref()))
        .parse()
        .map_err(|_| "invalid fixed settlement reference".to_owned())?;
    let movement = AtomicSettlementMovement {
        source: AssetId::of(pricing.asset_definition.clone(), row.subscriber.clone()),
        recipient: row.provider.clone(),
        quantity: pricing.amount.clone(),
    };
    let payments =
        AtomicSettlementMovements::try_from(vec![movement]).map_err(|e| e.to_string())?;
    Ok(SettleAtomic::new(
        network,
        SettlementId::new(row.subscriber.clone(), reference),
        payments,
        AtomicSettlementEscrows::empty(),
        height,
        Metadata::default(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_data_model::subscription::{
        SubscriptionBillFor, SubscriptionBilling, SubscriptionCadence,
        SubscriptionFixedPeriodCadence,
    };

    #[test]
    fn subscription_billing_signed_image_matches_the_compiled_profile() {
        assert_eq!(
            executable().as_ref(),
            iroha_data_model::subscription::fixed::PROGRAM
        );
    }

    #[test]
    fn subscription_identifiers_are_independent_of_ambient_layout() {
        use iroha_crypto::HashOf;
        use iroha_data_model::{
            asset::AssetDefinitionId,
            subscription::{SubscriptionFixedPricing, SubscriptionStatus},
        };
        use iroha_model_base::domain::DomainId;
        use iroha_primitives::numeric::Quantity;
        use iroha_test_samples::{ALICE_ID, BOB_ID};

        let domain = DomainId::try_new("billing", "universal").unwrap();
        let definition = |name: &str| {
            AssetDefinitionId::derive_from_components(domain.clone(), name.parse().unwrap())
        };
        let plan = SubscriptionPlan {
            provider: BOB_ID.clone(),
            pricing: SubscriptionPricing::Fixed(SubscriptionFixedPricing {
                amount: Quantity::from(120_u32),
                asset_definition: definition("cash"),
            }),
            billing: SubscriptionBilling {
                cadence: SubscriptionCadence::FixedPeriod(SubscriptionFixedPeriodCadence {
                    period_ms: 1_000,
                }),
                bill_for: SubscriptionBillFor::PreviousPeriod,
                retry_backoff_ms: 500,
                max_failures: 3,
                grace_ms: 0,
            },
        };
        let nft: NftId = "sub$billing.universal".parse().unwrap();
        let row = SubscriptionState {
            subscriber: ALICE_ID.clone(),
            provider: BOB_ID.clone(),
            plan_id: definition("membership"),
            current_period_start_ms: 9_000,
            current_period_end_ms: 10_000,
            next_charge_ms: 10_000,
            failure_count: 0,
            status: SubscriptionStatus::Active,
            usage_accumulated: Default::default(),
            billing_trigger_id: "pending".parse().unwrap(),
            cancel_at_period_end: false,
            cancel_at_ms: None,
        };
        let network =
            NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(b"billing")));
        let ids = || {
            (
                trigger_id(&nft, &row, &plan, row.next_charge_ms).unwrap(),
                settlement(network, NonZeroU64::MIN, &nft, &row, &plan)
                    .unwrap()
                    .settlement_id()
                    .clone(),
            )
        };
        let expected = ids();
        assert!(is_anchored(&expected.0));
        let canonical = norito::encode_canonical(&nft).unwrap();
        let alternate =
            norito::core::default_encode_flags() ^ norito::core::header_flags::COMPACT_LEN;
        let _ambient = norito::core::DecodeFlagsGuard::enter(alternate);
        assert_ne!(norito::to_bytes(&nft).unwrap(), canonical);
        assert_eq!(ids(), expected);
    }
}
