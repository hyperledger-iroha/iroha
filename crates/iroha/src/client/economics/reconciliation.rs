//! Same-height cross-check of a facility against its retained origination ledgers.
use super::*;
use iroha_data_model::governance::economics::TotalsV1;

impl Client {
    /// Read and reconcile the complete predecessor chain for a facility observation.
    /// Each response must have the same network and committed height. Start again
    /// from a new head if a block commits during the reads. This checks the
    /// consistency of signed queries, without certifying the remote State.
    ///
    /// # Errors
    /// Refuses missing or repeated terms, mixed snapshots, inconsistent balances,
    /// and chains longer than the caller's request bound. No partial result passes.
    pub fn reconcile_economic_facility(
        &self,
        view: &FacilityReadV1,
        max_mandates: u64,
    ) -> Result<()> {
        eyre::ensure!(
            (view.network, &view.account) == (self.network_id, &self.account),
            "foreign economic facility observation"
        );
        reconcile(view, max_mandates, |id| self.get_economic_mandate(id))
    }
}

fn reconcile(
    view: &FacilityReadV1,
    max_mandates: u64,
    mut read: impl FnMut(Id) -> Result<MandateReadV1>,
) -> Result<()> {
    let head = view
        .head
        .as_ref()
        .ok_or_else(|| eyre!("missing economic facility"))?;
    eyre::ensure!(
        head.sequence != 0 && head.sequence <= max_mandates,
        "economic mandate count exceeds the requested range"
    );
    head.validate_exposure()
        .map_err(|e| eyre!("invalid facility balances: {e:?}"))?;
    let mut remaining = head.totals;
    // Administration and reserved payouts belong to the facility. Public
    // custody already excludes private civic funds. Never subtract the
    // account-specific claimable balance, which may include civic income.
    remaining.custody = remaining
        .custody
        .checked_sub(remaining.administration)
        .and_then(|balance| balance.checked_sub(remaining.reserved_payouts))
        .ok_or_else(|| eyre!("uncovered economic administration or payout reserves"))?;
    remaining.administration = 0;
    remaining.reserved_payouts = 0;
    let mut live = head.exposure.live_orders;
    let mut current = Some(head.mandate);
    let mut seen = std::collections::BTreeSet::new();
    for sequence in (1..=head.sequence).rev() {
        let id = current.ok_or_else(|| eyre!("missing economic predecessor"))?;
        eyre::ensure!(seen.insert(id), "repeated economic mandate");
        let observation = read(id)?;
        eyre::ensure!(
            observation.height == view.height
                && observation.network == view.network
                && observation.mandate == id,
            "economic reads span different snapshots or mandates"
        );
        let row = observation
            .summary
            .ok_or_else(|| eyre!("missing economic mandate"))?;
        row.validate()
            .map_err(|e| eyre!("invalid mandate balances: {e:?}"))?;
        eyre::ensure!(
            row.mandate == id
                && row.facility == view.facility
                && row.sequence == sequence
                && row.funding == head.funding
                && row.currency == head.currency,
            "economic mandate terms disagree with the facility"
        );
        let debit = |n: u64, amount: u64| {
            n.checked_sub(amount)
                .ok_or_else(|| eyre!("mandate exceeds the remaining facility balance"))
        };
        live = debit(live, row.outcomes.live)?;
        let t = row.totals;
        remaining = TotalsV1 {
            issued: debit(remaining.issued, t.issued)?,
            retired: debit(remaining.retired, t.retired)?,
            reserved_issue: debit(remaining.reserved_issue, t.reserved_issue)?,
            outstanding: debit(remaining.outstanding, t.outstanding)?,
            undrawn: debit(remaining.undrawn, t.undrawn)?,
            released: debit(remaining.released, t.released)?,
            at_risk: debit(remaining.at_risk, t.at_risk)?,
            realized: debit(remaining.realized, t.realized)?,
            recovered: debit(remaining.recovered, t.recovered)?,
            returned: debit(remaining.returned, t.returned)?,
            fees: debit(remaining.fees, t.fees)?,
            custody: debit(remaining.custody, t.custody)?,
            administration: debit(remaining.administration, t.administration)?,
            reserved_payouts: debit(remaining.reserved_payouts, t.reserved_payouts)?,
            junior_undrawn: debit(remaining.junior_undrawn, t.junior_undrawn)?,
            junior_released: debit(remaining.junior_released, t.junior_released)?,
            junior_lost: debit(remaining.junior_lost, t.junior_lost)?,
            junior_recovered: debit(remaining.junior_recovered, t.junior_recovered)?,
        };
        current = row.predecessor;
    }
    eyre::ensure!(
        current.is_none() && live == 0 && remaining == TotalsV1::default(),
        "unattributed economic facility balances or obligations"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_data_model::governance::economics::reads::{
        ApplicationOutcomesV1, ExposureV1, MandateSummaryV1,
    };

    #[test]
    fn reconciliation_checks_both_network_and_viewer_before_any_lookup() {
        use crate::client::evidence_http_tests::{base_url, client_with_base_url};

        let client = client_with_base_url(base_url());
        let mut view =
            FacilityReadV1::project(client.network_id, 12, [1; 32], client.account.clone(), None)
                .unwrap();
        let reason = |view: &FacilityReadV1| {
            client
                .reconcile_economic_facility(view, 1)
                .unwrap_err()
                .to_string()
        };
        assert_eq!(reason(&view), "missing economic facility");
        view.account = client_with_base_url(base_url()).account;
        assert_ne!(view.account, client.account);
        assert_eq!(reason(&view), "foreign economic facility observation");
        view.account = client.account.clone();
        view.network = iroha_data_model::NetworkId::from_genesis_hash(
            iroha_crypto::HashOf::from_untyped_unchecked(iroha_crypto::Hash::new(b"other network")),
        );
        assert_ne!(view.network, client.network_id);
        assert_eq!(reason(&view), "foreign economic facility observation");
    }

    #[test]
    fn same_height_chain_preserves_original_custody_and_counts_administration_once() {
        let first: MandateV1 = read_frame(include_bytes!(
            "../../../../../fixtures/governance/parliament_funded_v1.nrt"
        ))
        .unwrap();
        let network = iroha_data_model::NetworkId::from_genesis_hash(
            iroha_crypto::HashOf::from_untyped_unchecked(iroha_crypto::Hash::prehashed(first.root)),
        );
        let mut second = first.clone();
        second.sequence = 2;
        second.predecessor = Some(first.id().unwrap());
        let mut origins = Vec::new();
        for m in [&first, &second] {
            let mut row = MandateSummaryV1::new(m).unwrap();
            row.outcomes = ApplicationOutcomesV1 {
                filed: 1,
                live: 1,
                ..Default::default()
            };
            row.totals = TotalsV1 {
                released: 100,
                outstanding: 80,
                returned: 20,
                undrawn: 20,
                custody: 30,
                at_risk: 90,
                ..Default::default()
            };
            origins.push(MandateReadV1::project(network, 33, row.mandate, Some(row)).unwrap());
        }
        let reserve = first.limits.administration;
        let totals = TotalsV1 {
            released: 200,
            outstanding: 160,
            returned: 40,
            undrawn: 40,
            custody: 60 + reserve + 18,
            reserved_payouts: 18,
            at_risk: 180,
            administration: reserve,
            ..Default::default()
        };
        let mut head = FacilityReadV1::project(
            network,
            33,
            first.facility,
            first.manager.clone(),
            Some((
                second,
                EconomicActionV1::Amend,
                totals,
                9,
                ExposureV1 {
                    live_orders: 2,
                    ..Default::default()
                },
            )),
        )
        .unwrap();
        head.claimable = 42;
        assert!(reconcile(&head, 1, |_| panic!("over-budget query")).is_err());
        let check = |rows: &[MandateReadV1]| {
            let mut rows = rows.iter().rev();
            reconcile(&head, 2, |_| {
                rows.next().cloned().ok_or_else(|| eyre!("absent"))
            })
        };
        check(&origins).unwrap();
        assert!(check(&origins[1..]).is_err());
        for i in 0..11 {
            let mut rows = origins.clone();
            let row = rows[0].summary.as_mut().unwrap();
            match i {
                0 => row.totals.custody += 1,
                1 => row.totals.custody -= 1,
                2 => row.currency.scale += 1,
                3 => row.facility = [8; 32],
                4 => row.sequence += 1,
                5 => rows[0].height += 1,
                6 => rows.reverse(),
                7 => {
                    row.outcomes.filed += 1;
                    row.outcomes.live += 1;
                }
                8 => row.totals.at_risk -= 1,
                9 => row.totals.reserved_payouts = 1,
                _ => row.mandate = [91; 32],
            }
            assert!(check(&rows).is_err(), "variant {i}");
        }
    }
}
