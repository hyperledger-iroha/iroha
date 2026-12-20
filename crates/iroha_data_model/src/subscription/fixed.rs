//! Identity and signing inputs for an automatic fixed-price subscription.
//!
//! The client and the host must derive the same one-shot from the signed terms.

use super::{
    SubscriptionBillFor, SubscriptionBilling, SubscriptionCadence, SubscriptionPlan,
    SubscriptionPricing, SubscriptionState,
};
use crate::{nft::NftId, trigger::TriggerId};
use iroha_crypto::Hash;

const PREFIX: &str = "sub_fixed_";

/// Exact C10 ABI V1 callback accepted in a fixed-price draft. Pin the full image
/// so clients can check it without linking the VM. Core checks it against the
/// compiled header, the selected profile and the two instructions in the ABI.
pub const PROGRAM: &[u8; 56] = &[
    0x49, 0x56, 0x4d, 0x00, 0x01, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01,
    0xb0, 0x5e, 0x5d, 0x8c, 0x2b, 0xc7, 0x0b, 0x68, 0x20, 0x03, 0x03, 0x47, 0xbf, 0x3a, 0x75, 0xb4,
    0x21, 0x86, 0xf7, 0x31, 0x1c, 0x72, 0x6d, 0x1b, 0xa7, 0xe7, 0x53, 0x3b, 0xa4, 0xe3, 0x94, 0x39,
    0xa5, 0x00, 0x00, 0x60, 0x00, 0x00, 0x00, 0x49,
];

/// Identify the reserved name family for draft protection. A prefix alone
/// never authorizes execution or authenticates a pending payment.
#[must_use]
pub fn is_anchored(id: &TriggerId) -> bool {
    id.to_string().starts_with(PREFIX)
}

/// An advance subscription starts with the window it will buy. After the
/// first payment, the last paid window ends at the next nominal charge.
/// Arrears always bill the completed window.
fn valid_period(billing: SubscriptionBilling, start: u64, end: u64, due: u64) -> bool {
    if start >= end
        || !(end == due || (billing.bill_for == SubscriptionBillFor::NextPeriod && start == due))
    {
        return false;
    }
    match billing.cadence {
        SubscriptionCadence::FixedPeriod(cadence) => {
            end - start == cadence.period_ms && due.checked_add(cadence.period_ms).is_some()
        }
        SubscriptionCadence::MonthlyCalendar(cadence) => {
            use iroha_primitives::calendar::{BillingPeriod, monthly_billing_period};
            let period = |at| {
                monthly_billing_period(
                    at,
                    cadence.anchor_day,
                    cadence.anchor_time_ms,
                    BillingPeriod::Next,
                )
            };
            period(start).is_ok_and(|p| p.start_ms == start && p.end_ms == end)
                && period(due).is_ok_and(|p| p.start_ms == due && p.end_ms > due)
        }
    }
}

/// Bind the next one-shot to the approved plan, original invoice and current
/// failure ordinal. The predecessor ID is absent so the fresh identity can be
/// independently recomputed at the next wake.
///
/// # Errors
/// Returns an error for usage pricing, inconsistent parties, an early wake or
/// a noncanonical input. An edited plan cannot silently change an enrolled price.
pub fn trigger_id(
    nft: &NftId,
    row: &SubscriptionState,
    plan: &SubscriptionPlan,
    wake_ms: u64,
) -> Result<TriggerId, String> {
    let SubscriptionPricing::Fixed(pricing) = &plan.pricing else {
        return Err("fixed billing requires a fixed price".into());
    };
    if pricing.amount.is_zero()
        || row.provider != plan.provider
        || row.provider == row.subscriber
        || !valid_period(
            plan.billing,
            row.current_period_start_ms,
            row.current_period_end_ms,
            row.next_charge_ms,
        )
        || !row.usage_accumulated.is_empty()
        || wake_ms < row.next_charge_ms
        || (row.failure_count == 0 && wake_ms != row.next_charge_ms)
        || (row.failure_count != 0 && wake_ms - row.next_charge_ms < plan.billing.retry_backoff_ms)
        || plan.billing.retry_backoff_ms == 0
        || row.failure_count >= plan.billing.max_failures
    {
        return Err("invalid fixed subscription or retry schedule".into());
    }
    let mut input = b"iroha:subscription:fixed:trigger:v1".to_vec();
    for value in [
        norito::encode_canonical(nft),
        norito::encode_canonical(&row.plan_id),
        norito::encode_canonical(&row.subscriber),
        norito::encode_canonical(plan),
    ] {
        input.extend_from_slice(Hash::new(value.map_err(|e| e.to_string())?).as_ref());
    }
    for time in [
        row.current_period_start_ms,
        row.current_period_end_ms,
        row.next_charge_ms,
        wake_ms,
    ] {
        input.extend_from_slice(&time.to_be_bytes());
    }
    input.extend_from_slice(&row.failure_count.to_be_bytes());
    format!("{PREFIX}{}", hex::encode(Hash::new(input).as_ref()))
        .parse()
        .map_err(|_| "invalid fixed subscription trigger identifier".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::subscription::{SubscriptionFixedPeriodCadence, SubscriptionMonthlyCalendarCadence};
    use iroha_primitives::calendar::MS_PER_DAY;

    #[test]
    fn reserved_family_is_distinct_from_an_ordinary_billing_id() {
        assert!(is_anchored(&"sub_fixed_draft".parse().unwrap()));
        assert!(!is_anchored(&"sub_bill_draft".parse().unwrap()));
    }

    #[test]
    fn subscription_period_checks_both_advance_windows_and_arrears() {
        let mut billing = SubscriptionBilling {
            cadence: SubscriptionCadence::FixedPeriod(SubscriptionFixedPeriodCadence {
                period_ms: 1_000,
            }),
            bill_for: SubscriptionBillFor::PreviousPeriod,
            retry_backoff_ms: 500,
            max_failures: 3,
            grace_ms: 0,
        };
        assert!(valid_period(billing, 9_000, 10_000, 10_000));
        assert!(!valid_period(billing, 9_000, 10_000, 10_501));
        assert!(!valid_period(billing, 10_000, 11_000, 10_000));
        billing.bill_for = SubscriptionBillFor::NextPeriod;
        assert!(valid_period(billing, 10_000, 11_000, 10_000));
        assert!(valid_period(billing, 10_000, 11_000, 11_000));
        assert!(!valid_period(billing, 10_001, 11_000, 11_000));
        assert!(!valid_period(billing, u64::MAX - 1_000, u64::MAX, u64::MAX));

        // January 31, February 28, March 31, 1970, all at midnight UTC.
        billing.cadence =
            SubscriptionCadence::MonthlyCalendar(SubscriptionMonthlyCalendarCadence {
                anchor_day: 31,
                anchor_time_ms: 0,
            });
        let [jan, feb, mar] = [30, 58, 89].map(|day| day * MS_PER_DAY);
        assert!(valid_period(billing, jan, feb, jan));
        assert!(valid_period(billing, jan, feb, feb));
        assert!(valid_period(billing, feb, mar, mar));
        assert!(!valid_period(billing, jan + 1, feb + 1, feb + 1));
        assert!(!valid_period(billing, jan, mar, mar));
    }
}
