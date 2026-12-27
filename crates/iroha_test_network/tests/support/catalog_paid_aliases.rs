//! Paid SNS ownership and exact charges across the four-validator catalog replays.

use super::*;
use iroha::{query::QueryError, sns::SnsNamespacePath};
use iroha_data_model::{
    ValidationFail,
    account::address::ChainDiscriminantGuard,
    alias_setup::{ALIAS_LEASE_YEAR_MS, AliasDataspaceBootstrapGrantV1},
    asset::{Asset, AssetDefinitionId, AssetId},
    prelude::FindAssetById,
    query::error::{FindError, QueryExecutionFail},
    sns::{NameRecordV1, NameStatus, SuffixPolicyV1},
};
use iroha_primitives::numeric::Quantity;

const NAMESPACES: [SnsNamespacePath; 2] =
    [SnsNamespacePath::Dataspace, SnsNamespacePath::AccountAlias];

#[derive(Clone)]
pub(crate) struct Rent {
    grant: AliasDataspaceBootstrapGrantV1,
    policies: [SuffixPolicyV1; 2],
    asset: AssetDefinitionId,
    collector_before: Quantity,
}

#[derive(PartialEq, Eq)]
struct LeaseState {
    leases: Vec<NameRecordV1>,
    owner_balance: Quantity,
    collector_balance: Quantity,
}

pub(crate) struct Deployment {
    pub(crate) phases: Box<[SignedTransaction; 3]>,
    rent: Rent,
    leases: Vec<NameRecordV1>,
}

fn exact_holding(id: &AssetId, reply: Result<Asset, QueryError>) -> Result<Quantity> {
    let asset = reply?;
    ensure!(
        &asset.id == id,
        "balance returned another account, asset or scope"
    );
    Ok(asset.value)
}

#[test]
fn paid_alias_balance_requires_the_exact_funded_holding() -> Result<()> {
    use iroha_data_model::{asset::AssetBalanceScope, parameter::system::SumeragiNposParameters};
    use iroha_test_samples::{ALICE_ID, BOB_ID};

    let definition = SumeragiNposParameters::default().xor_asset_definition_id;
    let id = AssetId::new(definition.clone(), ALICE_ID.clone());
    let missing = QueryError::Validation(ValidationFail::QueryFailed(QueryExecutionFail::Find(
        FindError::Asset(Box::new(id.clone())),
    )));
    assert_eq!(
        exact_holding(&id, Ok(Asset::new(id.clone(), 7_u64)))?,
        Quantity::from(7_u64)
    );
    assert!(exact_holding(&id, Err(missing)).is_err());
    for other in [
        AssetId::new(definition.clone(), BOB_ID.clone()),
        AssetId::with_scope(
            definition,
            ALICE_ID.clone(),
            AssetBalanceScope::Dataspace(DataSpaceId::new(5)),
        ),
    ] {
        assert!(exact_holding(&id, Ok(Asset::new(other, 7_u64))).is_err());
    }
    assert!(exact_holding(&id, Err(QueryError::UnexpectedOutput("wrong type".into()))).is_err());
    Ok(())
}

fn collector_opening_balance(
    id: &AssetId,
    response: Result<Asset, QueryError>,
) -> Result<Quantity> {
    match response {
        Err(QueryError::Validation(ValidationFail::QueryFailed(QueryExecutionFail::Find(
            FindError::Asset(missing),
        )))) if missing.as_ref() == id => Ok(Quantity::zero()),
        other => exact_holding(id, other),
    }
}

#[test]
fn collector_opening_balance_accepts_only_the_exact_holding_or_its_typed_absence() -> Result<()> {
    use iroha_model_base::domain::DomainId;
    use iroha_test_samples::{ALICE_ID, BOB_ID};

    let definition = AssetDefinitionId::derive_from_components(
        DomainId::try_new("collector", "universal")?,
        "xor".parse()?,
    );
    let id = AssetId::new(definition.clone(), ALICE_ID.clone());
    let other = AssetId::new(definition, BOB_ID.clone());
    let missing = |asset| {
        Err(QueryError::Validation(ValidationFail::QueryFailed(
            QueryExecutionFail::Find(FindError::Asset(Box::new(asset))),
        )))
    };
    assert_eq!(
        collector_opening_balance(&id, Ok(Asset::new(id.clone(), 7_u32)))?,
        Quantity::from(7_u32)
    );
    assert_eq!(
        collector_opening_balance(&id, missing(id.clone()))?,
        Quantity::zero()
    );
    assert!(collector_opening_balance(&id, missing(other.clone())).is_err());
    assert!(collector_opening_balance(&id, Ok(Asset::new(other, 7_u32))).is_err());
    assert!(collector_opening_balance(&id, Err(QueryError::Other(eyre!("unavailable")))).is_err());
    Ok(())
}

impl Rent {
    pub(crate) async fn before(client: &Client, alias: &str, owner: AccountId) -> Result<Self> {
        let grant = AliasDataspaceBootstrapGrantV1::try_new(alias, owner)?;
        let client =
            client.with_request_deadline(std::time::Instant::now() + FUNCTIONAL_FINALITY_TIMEOUT);
        read_on_dedicated_thread(move || {
            let _profile =
                ChainDiscriminantGuard::enter(client.to_builder().account_chain_discriminant);
            let [space, account] = NAMESPACES.map(|ns| client.sns().get_policy(ns.suffix_id()));
            let policies = [space?, account?];
            let collector = &policies[0].fund_splitter_account;
            ensure!(
                collector != &grant.owner
                    && collector == &policies[1].fund_splitter_account
                    && policies[0].payment_asset_id == policies[1].payment_asset_id,
                "paid aliases must fund the same independent collector"
            );
            let asset = AssetDefinitionId::parse_address_literal(&policies[0].payment_asset_id)?;
            let id = AssetId::new(asset.clone(), collector.clone());
            // The collector may not own a holding until the first lease.
            // Iterable account queries cannot span multiple data spaces.
            let collector_before = collector_opening_balance(
                &id,
                client.query_single(FindAssetById::new(id.clone())),
            )?;
            Ok(Self {
                grant,
                policies,
                asset,
                collector_before,
            })
        })
        .await
    }

    async fn read(&self, client: &Client) -> Result<LeaseState> {
        let client =
            client.with_request_deadline(std::time::Instant::now() + FUNCTIONAL_FINALITY_TIMEOUT);
        let rent = self.clone();
        read_on_dedicated_thread(move || {
            let _profile =
                ChainDiscriminantGuard::enter(client.to_builder().account_chain_discriminant);
            let grant = &rent.grant;
            let params = client.get_parameters()?;
            let stored = params
                .custom()
                .get(&grant.parameter_id()?)
                .ok_or_else(|| eyre!("paid owner grant missing"))?;
            ensure!(
                AliasDataspaceBootstrapGrantV1::from_custom_parameter(stored)?.as_ref()
                    == Some(grant),
                "paid owner grant changed"
            );
            let name = grant.dataspace.canonical_text();
            let names = [name.clone(), format!("admin@{name}")];
            let mut records = Vec::new();
            for ((ns, literal), policy) in NAMESPACES.into_iter().zip(names).zip(&rent.policies) {
                ensure!(
                    client.sns().get_policy(ns.suffix_id())? == *policy,
                    "paid suffix policy changed"
                );
                let record = client
                    .sns()
                    .get_name_optional(ns, &literal)?
                    .ok_or_else(|| eyre!("paid alias {literal} missing"))?;
                ensure!(
                    record.name_hash == record.selector.name_hash()
                        && record.owner == grant.owner
                        && record.ownership_generation == 1
                        && record.status == NameStatus::Active
                        && record.expires_at_ms.checked_sub(record.registered_at_ms)
                            == Some(ALIAS_LEASE_YEAR_MS)
                        && record.grace_expires_at_ms.checked_sub(record.expires_at_ms)
                            == Some(u64::from(policy.grace_period_days) * 86_400_000)
                        && record
                            .redemption_expires_at_ms
                            .checked_sub(record.grace_expires_at_ms)
                            == Some(u64::from(policy.redemption_period_days) * 86_400_000),
                    "paid alias {literal} changed identity, ownership or term"
                );
                records.push(record);
            }
            let balance = |who: &AccountId| -> Result<Quantity> {
                let id = AssetId::new(rent.asset.clone(), who.clone());
                exact_holding(&id, client.query_single(FindAssetById::new(id.clone())))
            };
            Ok(LeaseState {
                leases: records,
                owner_balance: balance(&grant.owner)?,
                collector_balance: balance(&rent.policies[0].fund_splitter_account)?,
            })
        })
        .await
    }

    pub(crate) async fn completed(
        self,
        clients: &[Client],
        phases: [SignedTransaction; 3],
    ) -> Result<Deployment> {
        ensure!(
            clients.len() == 4,
            "paid alias recovery requires four validators"
        );
        let snapshots = try_join_all(clients.iter().map(|client| self.read(client))).await?;
        ensure!(
            snapshots.iter().all(|value| value == &snapshots[0]),
            "paid lease state differs across validators"
        );
        // Later catalog writes can charge the steward. Compare its exact
        // credit while the three deployment transactions are the only work.
        ensure!(
            snapshots[0].collector_balance == self.collector_before.checked_add(&Quantity::one())?,
            "the two half-unit leases did not credit the collector exactly once"
        );
        Ok(Deployment {
            phases: Box::new(phases),
            rent: self,
            leases: snapshots[0].leases.clone(),
        })
    }
}

impl Deployment {
    pub(super) async fn verify(
        &self,
        peer: &CatalogPeer,
        finality: &FixtureFinality,
    ) -> Result<Quantity> {
        let LeaseState {
            leases,
            owner_balance,
            collector_balance,
        } = self.rent.read(&peer.client).await?;
        ensure!(
            leases == self.leases,
            "catalog replay replaced a paid lease"
        );
        // This dedicated owner was funded with 100 at genesis and signs only
        // these three phases. Charge actual certified fees, never quote limits.
        let mut expected = Quantity::from(100_u32).checked_sub(&Quantity::one())?;
        // Fetch each peer's current records again after restart. The cached
        // certificates authenticate these reads, independent of HTTP status.
        let client = peer
            .client
            .with_request_deadline(std::time::Instant::now() + FUNCTIONAL_FINALITY_TIMEOUT);
        let hashes = self
            .phases
            .each_ref()
            .map(SignedTransaction::hash_as_entrypoint);
        let records = read_on_dedicated_thread(move || {
            hashes
                .into_iter()
                .map(|hash| Ok(client.get_successful_transaction_details(hash)?.transaction))
                .collect::<Result<Vec<_>>>()
        })
        .await?;
        let mut phases = self.phases.iter().zip(&records);
        let mut last = 0;
        let cache = finality.peers[&peer.peer_id]
            .lock()
            .map_err(|_| eyre!("catalog proof cache poisoned"))?;
        for (&height, verified) in cache.verified.range(2..) {
            for (index, input) in verified.block().network_entrypoints().enumerate() {
                if input.authority_opt() != Some(&self.rent.grant.owner) {
                    continue;
                }
                let (phase, committed) = phases
                    .next()
                    .ok_or_else(|| eyre!("repeated paid deployment transaction"))?;
                ensure!(
                    height > last
                        && matches!(input, TransactionEntrypoint::External(tx) if tx == phase),
                    "paid deployment changed signed identity or execution order"
                );
                last = height;
                verified.verify_committed_transaction(&finality.network_id, committed)?;
                ensure!(
                    usize::try_from(committed.entrypoint_proof.leaf_index())? == index,
                    "paid transaction proof selected another network input"
                );
                let fee = committed
                    .result()
                    .nexus_fee_receipt()
                    .ok_or_else(|| eyre!("paid deployment fee missing"))?;
                fee.validate_for_network_input(input, height)
                    .map_err(|error| eyre!(error))?;
                ensure!(
                    fee.fee_asset_id == self.rent.asset,
                    "paid deployment fee asset changed"
                );
                expected = expected.checked_sub(&fee.fee_amount)?;
            }
        }
        ensure!(
            phases.next().is_none() && expected == owner_balance,
            "paid deployment omitted a phase or changed the exact owner debit"
        );
        Ok(collector_balance)
    }
}
