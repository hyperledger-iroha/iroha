//! One origination mandate, including servicing performed after a handoff.
use super::*;
use crate::governance::economics::guidance::MAX_PAID_APPLICATIONS;

/// Application outcomes. Each filed order is either live or in exactly one
/// final category. A failed transaction never counts as a filed application.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::governance::economics::reads::ApplicationOutcomesV1")]
pub struct ApplicationOutcomesV1 {
    /// Accepted applications, including those still seeking quotes.
    pub filed: u64,
    /// Open applications, service and unrecovered losses.
    pub live: u64,
    /// Subset of live orders with uncollected write-offs.
    pub impaired: u64,
    /// Closed without an offer after every invited provider expressly refused.
    pub refused: u64,
    /// Producer declined despite receiving at least one offer.
    pub declined: u64,
    /// Producer withdrew without an offer before all providers refused.
    pub withdrawn: u64,
    /// Expired or extinguished without any supplier payment.
    pub lapsed: u64,
    /// Up-front funds reached the supplier but no principal was drawn.
    pub upfront_only: u64,
    /// All actual draws discharged without a write-off, including partial delivery.
    pub repaid: u64,
    /// Protection covered the full remaining principal at write-off.
    pub covered: u64,
    /// A write-off required later recovery and is now fully collected.
    pub recovered: u64,
}

/// One certified paid-cost intake. Each application receives exactly one
/// zero or positive fill. A partial award counts as one positive fill.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::governance::economics::reads::ClearingOutcomesV1")]
pub struct ClearingOutcomesV1 {
    /// Committed height of the auditor's seal.
    pub sealed_at: u64,
    /// Exclusive expiry height of awards under the original terms.
    pub expires_at: u64,
    /// Excluded or unfunded applications in the certified intake.
    pub zero_fill: u64,
    /// Applications with a positive award, including any since filed.
    pub positive: u64,
}

/// Public amounts for orders originating under a single set of immutable terms.
/// Shared administration, reserved payouts and civic funds are excluded. A successor never
/// inherits another mandate's reported originations or replenishes its limits.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::governance::economics::reads::MandateSummaryV1")]
pub struct MandateSummaryV1 {
    /// Digest of the original terms.
    pub mandate: Id,
    /// Persistent facility owning the limits across all mandate revisions.
    pub facility: Id,
    /// Ordinal in this facility's history.
    pub sequence: u64,
    /// Previous mandate digest, absent only for the initial grant.
    pub predecessor: Option<Id>,
    /// Legal funding regime.
    pub funding: FundingV1,
    /// Common asset and minor-unit scale.
    pub currency: CurrencyV1,
    /// Balances attributable to these orders alone.
    pub totals: TotalsV1,
    /// Counts without participants, business identities, offers or explanations.
    pub outcomes: ApplicationOutcomesV1,
    /// Present only after a paid-cost seal. Each filed order uses one positive
    /// award even if the order later lapses or the producer declines.
    pub clearing: Option<ClearingOutcomesV1>,
}

impl MandateSummaryV1 {
    /// Start an empty origination ledger for a valid loan mandate.
    ///
    /// # Errors
    /// Rejects invalid terms and unsupported funding regimes.
    pub fn new(m: &MandateV1) -> Result<Self, RefusalV1> {
        let row = Self {
            mandate: m.id()?,
            facility: m.facility,
            sequence: m.sequence,
            predecessor: m.predecessor,
            funding: m.funding,
            currency: m.currency.clone(),
            totals: TotalsV1::default(),
            outcomes: ApplicationOutcomesV1::default(),
            clearing: None,
        };
        row.validate()?;
        Ok(row)
    }

    /// Reconcile principal by source and application counts by disposition.
    /// Arithmetic is widened before adding independent historical counters.
    ///
    /// # Errors
    /// Rejects inconsistent metadata, cash, circulation, losses or counts.
    pub fn validate(&self) -> Result<(), RefusalV1> {
        let a = self.outcomes;
        let t = self.totals;
        let n = u128::from;
        if let Some(c) = self.clearing {
            // Even a fully excluded intake has at least one application.
            // A positive award must leave time to close quotes and select.
            let applications = n(c.zero_fill) + n(c.positive);
            if c.sealed_at <= 1
                || c.expires_at <= c.sealed_at
                || (c.positive > 0 && c.expires_at - c.sealed_at <= 2)
                || !(1..=MAX_PAID_APPLICATIONS as u128).contains(&applications)
                || a.filed > c.positive
                || a.upfront_only != 0
                || t.junior_undrawn != 0
                || t.junior_released != 0
            {
                return Err(RefusalV1::Evidence);
            }
        }
        let accounted = [
            a.live,
            a.refused,
            a.declined,
            a.withdrawn,
            a.lapsed,
            a.upfront_only,
            a.repaid,
            a.covered,
            a.recovered,
        ]
        .into_iter()
        .map(n)
        .sum::<u128>();
        t.validate_principal(self.funding)?;
        let uncollected = n(t.realized - t.recovered) + n(t.junior_lost - t.junior_recovered);
        let recoveries = n(t.recovered) + n(t.junior_recovered);
        let collected = n(t.retired) + n(t.returned);
        let senior_collected = if self.funding == FundingV1::Productive {
            t.retired
        } else {
            t.returned
        };
        if self.mandate == [0; 32]
            || self.facility == [0; 32]
            || self.sequence == 0
            || (self.sequence == 1) != self.predecessor.is_none()
            || self
                .predecessor
                .is_some_and(|p| p == [0; 32] || p == self.mandate)
            || self.currency.scale > iroha_primitives::numeric::MAX_DECIMAL_SCALE
            || !matches!(self.funding, FundingV1::Productive | FundingV1::Subscribed)
            || accounted != n(a.filed)
            || a.impaired > a.live
            || t.administration != 0
            || t.reserved_payouts != 0
            // Each impaired order still owes at least one unit. Partial
            // recoveries can precede the first fully recovered order.
            || n(a.impaired) > uncollected
            || (a.impaired == 0 && uncollected != 0)
            || n(a.recovered) > recoveries
            || (a.impaired == 0 && a.recovered == 0 && recoveries != 0)
            // Collections against write-offs cannot also explain ordinary
            // repayments or use of first-loss funds. Protection covers only
            // senior principal, even if some junior principal was repaid.
            || n(a.repaid) + n(a.covered) + recoveries > collected
            || n(a.covered) + n(t.recovered) > n(senior_collected)
            || (a.live == a.impaired && (t.undrawn != 0 || t.outstanding != 0 || t.custody != 0))
            || (a.live == 0
                && a.repaid == 0
                && a.covered == 0
                && a.recovered == 0
                && t.released != 0)
            || t.fees != 0 && a.repaid == 0
        {
            return Err(RefusalV1::Evidence);
        }
        Ok(())
    }
}

/// Signed query observation for one origination mandate, including typed absence.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::governance::economics::reads::MandateReadV1")]
pub struct MandateReadV1 {
    /// Observed network.
    pub network: NetworkId,
    /// Height of the committed view.
    pub height: u64,
    /// Exact requested mandate digest.
    pub mandate: Id,
    /// Absent only for an unknown mandate.
    pub summary: Option<MandateSummaryV1>,
}

impl MandateReadV1 {
    /// Count positive awards that expired without a filed order. Absent until
    /// the observed height reaches the exclusive expiry, or without a seal.
    /// No timer transaction or successor mandate can rewrite this count.
    #[must_use]
    pub fn unfiled_at_expiry(&self) -> Option<u64> {
        let row = self.summary.as_ref()?;
        let clearing = row.clearing?;
        if self.height < clearing.expires_at {
            return None;
        }
        clearing.positive.checked_sub(row.outcomes.filed)
    }

    /// Bind the observed balances to the requested terms.
    ///
    /// # Errors
    /// Rejects a mismatched key or an inconsistent ledger.
    pub fn project(
        network: NetworkId,
        height: u64,
        mandate: Id,
        summary: Option<MandateSummaryV1>,
    ) -> Result<Self, RefusalV1> {
        if let Some(row) = &summary {
            if row.mandate != mandate || row.clearing.is_some_and(|c| c.sealed_at > height) {
                return Err(RefusalV1::Evidence);
            }
            row.validate()?;
        }
        Ok(Self {
            network,
            height,
            mandate,
            summary,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::governance::economics::{frame, sample_mandate};
    use iroha_crypto::{Hash, HashOf};

    #[test]
    fn g03_sealed_intake_counts_only_committed_filings_at_exclusive_expiry() {
        let network =
            NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::prehashed([72; 32])));
        let mut m = sample_mandate();
        m.rules.priority = [45; 32];
        let id = m.id().unwrap();
        let mut row = MandateSummaryV1::new(&m).unwrap();
        let project = |height, summary| MandateReadV1::project(network, height, id, Some(summary));
        assert_eq!(project(40, row.clone()).unwrap().unfiled_at_expiry(), None);
        let seal = ClearingOutcomesV1 {
            sealed_at: 11,
            expires_at: 30,
            zero_fill: 1,
            positive: 2,
        };
        row.clearing = Some(seal);
        row.outcomes.filed = 1;
        row.outcomes.withdrawn = 1;
        assert_eq!(project(10, row.clone()), Err(RefusalV1::Evidence));
        for (height, expected) in [(11, None), (29, None), (30, Some(1)), (31, Some(1))] {
            let view = project(height, row.clone()).unwrap();
            let decoded = read_frame::<MandateReadV1>(&frame(&view).unwrap()).unwrap();
            assert_eq!(decoded, view);
            assert_eq!(decoded.unfiled_at_expiry(), expected);
        }
        for (sealed_at, expires_at, zero_fill, positive) in [
            (1, 30, 1, 2),         // no earlier application cutoff
            (11, 11, 1, 2),        // expired at seal
            (11, 13, 1, 2),        // no selection window
            (11, 30, 0, 0),        // empty intake
            (11, 30, 1, 0),        // no award for the filed order
            (11, 30, u64::MAX, 2), // wrapped count
            (11, 30, MAX_PAID_APPLICATIONS as u64, 1),
        ] {
            row.clearing = Some(ClearingOutcomesV1 {
                sealed_at,
                expires_at,
                zero_fill,
                positive,
            });
            assert_eq!(project(30, row.clone()), Err(RefusalV1::Evidence));
        }
        row.outcomes = ApplicationOutcomesV1::default();
        row.clearing = Some(ClearingOutcomesV1 {
            sealed_at: 29,
            expires_at: 30,
            zero_fill: MAX_PAID_APPLICATIONS as u64,
            positive: 0,
        });
        assert_eq!(project(30, row).unwrap().unfiled_at_expiry(), Some(0));
    }

    #[test]
    fn original_orders_exclude_facility_payout_reserves() {
        let mut row = MandateSummaryV1::new(&sample_mandate()).unwrap();
        row.outcomes.filed = 1;
        row.outcomes.live = 1;
        row.totals.custody = 5;
        assert_eq!(row.validate(), Ok(()));
        row.totals.reserved_payouts = 5;
        assert_eq!(row.totals.validate_principal(row.funding), Ok(()));
        assert_eq!(row.validate(), Err(RefusalV1::Evidence));
    }

    #[test]
    fn each_reported_outcome_requires_distinct_principal() {
        let mut row = MandateSummaryV1::new(&sample_mandate()).unwrap();
        row.outcomes = ApplicationOutcomesV1 {
            filed: 2,
            live: 2,
            impaired: 2,
            ..Default::default()
        };
        row.totals = TotalsV1 {
            released: 2,
            realized: 1,
            returned: 1,
            ..Default::default()
        };
        // A single uncollected unit cannot keep two loans impaired.
        assert_eq!(row.validate(), Err(RefusalV1::Evidence));
        row.outcomes.impaired = 1;
        row.outcomes.live = 1;
        row.outcomes.covered = 1;
        assert_eq!(row.validate(), Ok(()));

        row.totals.returned = 2;
        row.totals.recovered = 1;
        row.outcomes.live = 0;
        row.outcomes.impaired = 0;
        row.outcomes.recovered = 1;
        assert_eq!(row.validate(), Ok(()));
        row.totals.realized = 2;
        row.totals.recovered = 2;
        assert_eq!(row.validate(), Err(RefusalV1::Evidence));
        row.outcomes.covered = 0;
        row.outcomes.repaid = 1;
        assert_eq!(row.validate(), Err(RefusalV1::Evidence));

        // Even ample ordinary receipts cannot hide a completed recovery.
        row.totals.released = 4;
        row.totals.returned = 4;
        row.outcomes.recovered = 0;
        row.outcomes.repaid = 2;
        assert_eq!(row.validate(), Err(RefusalV1::Evidence));
    }

    #[test]
    fn junior_repayment_and_partial_recovery_preserve_the_rank_of_collections() {
        let mut row = MandateSummaryV1::new(&sample_mandate()).unwrap();
        row.funding = FundingV1::Productive;
        row.outcomes = ApplicationOutcomesV1 {
            filed: 2,
            live: 1,
            impaired: 1,
            repaid: 1,
            ..Default::default()
        };
        row.totals = TotalsV1 {
            released: 2,
            issued: 1,
            realized: 1,
            junior_released: 1,
            returned: 1,
            ..Default::default()
        };
        // One order returned its junior draw and cancelled the senior draw.
        // A different order lost one senior unit.
        assert_eq!(row.validate(), Ok(()));
        row.outcomes.repaid = 0;
        row.outcomes.covered = 1;
        assert_eq!(row.validate(), Err(RefusalV1::Evidence));

        // One senior loss, a separate partially recovered junior loss, and a
        // protected write-off. Keep both impaired until each rank is paid.
        row.outcomes.filed = 3;
        row.outcomes.live = 2;
        row.outcomes.impaired = 2;
        row.totals = TotalsV1 {
            released: 7,
            issued: 5,
            retired: 4,
            realized: 1,
            junior_released: 2,
            junior_lost: 2,
            junior_recovered: 1,
            returned: 1,
            ..Default::default()
        };
        assert_eq!(row.validate(), Ok(()));
        row.totals.recovered = 1;
        row.totals.retired += 1;
        assert_eq!(row.validate(), Err(RefusalV1::Evidence));
        row.outcomes.live -= 1;
        row.outcomes.impaired -= 1;
        row.outcomes.recovered += 1;
        assert_eq!(row.validate(), Ok(()));
        row.totals.junior_recovered += 1;
        row.totals.returned += 1;
        row.outcomes.live -= 1;
        row.outcomes.impaired -= 1;
        row.outcomes.recovered += 1;
        assert_eq!(row.validate(), Ok(()));
    }

    #[test]
    fn mandate_observation_separates_unfinished_orders_from_terminal_outcomes() {
        let network =
            NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::prehashed([71; 32])));
        let m = sample_mandate();
        let id = m.id().unwrap();
        let mut row = MandateSummaryV1::new(&m).unwrap();
        assert_eq!(row.funding, FundingV1::Subscribed);
        let project = |r| MandateReadV1::project(network, 210, id, r);
        assert_eq!(project(None).unwrap().summary, None);
        row.outcomes = ApplicationOutcomesV1 {
            filed: 11,
            live: 3,
            impaired: 1,
            refused: 1,
            declined: 1,
            withdrawn: 1,
            lapsed: 1,
            upfront_only: 1,
            repaid: 1,
            covered: 1,
            recovered: 1,
        };
        row.totals = TotalsV1 {
            released: 400,
            returned: 340,
            realized: 50,
            recovered: 20,
            fees: 5,
            outstanding: 30,
            at_risk: 30,
            ..TotalsV1::default()
        };
        let view = project(Some(row.clone())).unwrap();
        assert_eq!(
            read_frame::<MandateReadV1>(&frame(&view).unwrap()),
            Ok(view)
        );
        for mutation in 0..10 {
            let mut changed = row.clone();
            match mutation {
                0 => changed.mandate = [9; 32],
                1 => changed.outcomes.refused += 1,
                2 => changed.outcomes.impaired = 0,
                3 => changed.outcomes.impaired = 4,
                4 => changed.outcomes.recovered = u64::MAX,
                5 => changed.totals.returned += 1,
                6 => changed.totals.administration = 1,
                7 => changed.predecessor = Some(changed.mandate),
                8 => changed.funding = FundingV1::Purchase,
                _ => changed.outcomes.impaired = 3,
            }
            assert_eq!(
                project(Some(changed)),
                Err(RefusalV1::Evidence),
                "{mutation}"
            );
        }
    }
}
