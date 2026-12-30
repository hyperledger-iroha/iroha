//! Exercise both deadlines from historical signed genesis using the normal block clock.

use std::time::{SystemTime, UNIX_EPOCH};

use iroha_data_model::{
    alias_setup::{AccountAliasRoleV1, AccountProvisionV1},
    isi::kaigi::{CreateKaigi, EndKaigi, RegisterKaigiRelay},
    kaigi::{
        KAIGI_CALL_LIFETIME_MS_V1, KAIGI_RELAY_LEASE_MS_V1, KaigiRelayRegistration,
        kaigi_relay_lease_key, kaigi_relay_metadata_key,
    },
};
use iroha_test_network::account_alias_setup_instruction;
use norito::json::Value;

use super::*;

pub(super) struct HistoricalCall {
    template: NewKaigi,
    base_ms: u64,
    pub(super) relay: KaigiRelayRegistration,
}

pub(super) fn provision(
    builder: NetworkBuilder,
    domain: &DomainId,
) -> Result<(NetworkBuilder, HistoricalCall)> {
    let mut template = NewKaigi::with_defaults(
        KaigiId::new(domain.clone(), "historical".parse()?),
        SAMPLE_GENESIS_ACCOUNT_ID.clone(),
    );
    template.room_policy = KaigiRoomPolicy::Public;
    let now = u64::try_from(SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis())?;
    // Leave an hour for the millisecond spacing of the genesis transactions.
    let base_ms = now
        .checked_sub(KAIGI_CALL_LIFETIME_MS_V1.max(KAIGI_RELAY_LEASE_MS_V1) + 3_600_000)
        .ok_or_else(|| eyre!("clock cannot represent historical genesis"))?;
    let relay = KaigiRelayRegistration {
        relay_id: SAMPLE_GENESIS_ACCOUNT_ID.clone(),
        hpke_public_key: relay::hpke_key(4)?,
        bandwidth_class: 1,
    };
    let builder = builder
        .with_genesis_creation_time_base_ms(base_ms)
        .with_genesis_instruction(account_alias_setup_instruction(
            &format!("pastrelay@{domain}"),
            &SAMPLE_GENESIS_ACCOUNT_ID,
            AccountProvisionV1::Existing,
            AccountAliasRoleV1::Primary,
        )?)
        .with_genesis_instruction(RegisterKaigiRelay {
            relay: relay.clone(),
        })
        .with_genesis_instruction(CreateKaigi {
            call: template.clone(),
            commitment: None,
            nullifier: None,
            roster_root: None,
            proof: None,
        });
    Ok((
        builder,
        HistoricalCall {
            template,
            base_ms,
            relay,
        },
    ))
}

impl HistoricalCall {
    pub(super) async fn check_projection(
        &self,
        clients: &[Client],
        expected: &KaigiRecord,
    ) -> Result<()> {
        identical_records(clients, &expected.id, Some(expected)).await?;
        let status = match expected.status {
            KaigiStatus::Active => "expired",
            KaigiStatus::Ended => "ended",
        };
        for client in clients {
            let client = client.clone();
            let id = expected.id.clone();
            let (view, descriptor, lease) = read_on_dedicated_thread(move || {
                let view = client.client().get_kaigi_call_json(&id)?;
                let domain = client
                    .client()
                    .query_single(FindDomainById::new(id.domain_id))?;
                let read = |key: Name| {
                    domain
                        .metadata()
                        .get(&key)
                        .ok_or_else(|| eyre!("missing {key}"))
                };
                let descriptor = read(kaigi_relay_metadata_key(&SAMPLE_GENESIS_ACCOUNT_ID)?)?
                    .try_into_any_norito::<KaigiRelayRegistration>()?;
                let lease = read(kaigi_relay_lease_key(&SAMPLE_GENESIS_ACCOUNT_ID)?)?
                    .try_into_any_norito::<u64>()?;
                Ok((view, descriptor, lease))
            })
            .await?;
            ensure!(
                view.get("status").and_then(Value::as_str) == Some(status)
                    && view.get("created_at_ms").and_then(Value::as_u64)
                        == Some(expected.created_at_ms)
                    && view.get("expires_at_ms").and_then(Value::as_u64)
                        == Some(expected.expires_at_ms())
                    && view.get("ended_at_ms").and_then(Value::as_u64) == expected.ended_at_ms,
                "historical call has the wrong public lifecycle"
            );
            ensure!(
                descriptor == self.relay
                    && lease == expected.created_at_ms + KAIGI_RELAY_LEASE_MS_V1,
                "historical lease or descriptor changed"
            );
        }
        Ok(())
    }

    pub(super) async fn finalize(
        &self,
        network: &sandbox::SerializedNetwork,
        clock: &LedgerClock,
        clients: &[Client],
        outsider: &Client,
    ) -> Result<KaigiRecord> {
        let genesis = network.genesis();
        let first = genesis
            .0
            .external_transactions()
            .next()
            .ok_or_else(|| eyre!("empty genesis"))?;
        ensure!(
            first.creation_time().as_millis() == u128::from(self.base_ms),
            "genesis signing changed the requested creation time"
        );
        let created = u64::try_from(genesis.0.header().creation_time().as_millis())?;
        let mut record = KaigiRecord::from_new(&self.template, created);
        let ledger_ms = clock.now().await?;
        ensure!(
            ledger_ms > record.expires_at_ms() && ledger_ms > created + KAIGI_RELAY_LEASE_MS_V1,
            "first funded block did not pass both deadlines"
        );
        self.check_projection(clients, &record).await?;
        let outsider_id = outsider.client().account();
        ensure!(
            outsider_id != &record.host && record.participants.is_empty(),
            "expiry must be exercised by an unrelated signer"
        );
        let end = EndKaigi {
            call_id: record.id.clone(),
            ended_at_ms: None,
            commitment: None,
            nullifier: None,
            roster_root: None,
            proof: None,
        };
        rejected_unchanged(
            clients,
            &clients[0],
            outsider,
            &record.id,
            "join-expired",
            invitation(&record.id, outsider_id),
            smart_contract_error("Kaigi expired; finalize with EndKaigi"),
            Some(&record),
        )
        .await?;
        rejected_unchanged(
            clients,
            &clients[0],
            outsider,
            &record.id,
            "backdate-expired",
            EndKaigi {
                ended_at_ms: Some(record.expires_at_ms()),
                ..end.clone()
            }
            .into(),
            smart_contract_error("expiry finalization takes only the Kaigi call ID"),
            Some(&record),
        )
        .await?;
        applied(clients, outsider, "finalize-expired", vec![end.into()]).await?;
        record.status = KaigiStatus::Ended;
        record.ended_at_ms = Some(record.expires_at_ms());
        self.check_projection(clients, &record).await?;
        Ok(record)
    }
}
