//! Compare the actual ledger accounts to the independently verified Stock award.
//! This is an extra assertion about the local replicas. No query result enters
//! wallet authorization or replaces a witnessed session proof.
use super::*;
use iroha::query::QueryError;
use iroha_data_model::{
    ValidationFail,
    query::error::{FindError, QueryExecutionFail},
};

#[derive(Clone, Debug, PartialEq, Eq)]
struct Balances {
    winner: Quantity,
    other: Quantity,
    reserve: Option<Quantity>,
}

fn read(client: &Client, asset: AssetId) -> Result<Option<Quantity>> {
    match client
        .client()
        .query_single(FindAssetById::new(asset.clone()))
    {
        Ok(found) if found.id() == &asset => Ok(Some(found.value().clone())),
        Ok(_) => Err(eyre!("wrong asset in Stock balance query")),
        Err(QueryError::Validation(ValidationFail::QueryFailed(QueryExecutionFail::Find(
            FindError::Asset(missing),
        )))) if missing.as_ref() == &asset => Ok(None),
        Err(error) => Err(eyre!(error)),
    }
}

/// All fees after checkpoint are paid by unrelated accounts. Neither driver's
/// balance can change except for the full payment to the original slot zero.
pub(in super::super) struct Audit {
    accounts: [AssetId; 3],
    before: Balances,
    prize: Quantity,
}

async fn balances(peer: &NetworkPeer, accounts: &[AssetId; 3]) -> Result<Balances> {
    let client = peer.client();
    let [winner, other, reserve] = accounts.clone();
    read_on_dedicated_thread(move || {
        Ok(Balances {
            winner: read(&client, winner)?.ok_or_else(|| eyre!("missing winner account asset"))?,
            other: read(&client, other)?.ok_or_else(|| eyre!("missing other entrant asset"))?,
            reserve: read(&client, reserve)?,
        })
    })
    .await
}

impl Audit {
    pub(in super::super) async fn at_checkpoint(
        network: &Network,
        row: &ReplayGameSessionV1,
        pricing: Pricing,
    ) -> Result<Self> {
        let [winner, other] = row.participants.as_slice() else {
            return Err(eyre!("expected two funded drivers"));
        };
        let asset = |id: &AccountId| AssetId::new(row.asset_definition.clone(), id.clone());
        let accounts = [
            asset(&winner.account),
            asset(&other.account),
            asset(&row.custody),
        ];
        let before = balances(&network.peers()[0], &accounts).await?;
        let prize = Quantity::from(pricing.prize());
        ensure!(
            before.reserve.as_ref() == Some(&prize)
                && row.liability == prize
                && row.stake == Quantity::from(pricing.stake()),
            "wrong funded reserve at checkpoint"
        );
        if pricing == Pricing::OneXor {
            // The unrelated payer funds commissioning and settlement. The
            // drivers started with exactly 1,000,000 XOR each in this fixture.
            let staked = Quantity::from(999_999_u32);
            let host_fee = staked.checked_sub(&before.winner)?;
            let guest_fee = staked.checked_sub(&before.other)?;
            pricing.check(&guest_fee)?;
            ensure!(
                !host_fee.is_zero() && host_fee <= "0.05".parse()?,
                "wrong host fees"
            );
            ensure!(
                before.winner.checked_add(&prize)? >= "1000000.95".parse()?,
                "winner net gain below 0.95 XOR"
            );
        }
        let audit = Self {
            accounts,
            before,
            prize,
        };
        audit.verify(network, false).await?;
        Ok(audit)
    }

    pub(in super::super) async fn verify(&self, network: &Network, paid: bool) -> Result<()> {
        let expected = if paid {
            Balances {
                winner: self.before.winner.checked_add(&self.prize)?,
                other: self.before.other.clone(),
                reserve: None,
            }
        } else {
            self.before.clone()
        };
        ensure!(network.peers().len() == 4, "expected four Stock replicas");
        for peer in network.peers().iter().chain(network.committee_validators()) {
            ensure!(
                balances(peer, &self.accounts).await? == expected,
                "Stock driver credit or reserve differs from the expected payment"
            );
        }
        Ok(())
    }
}
