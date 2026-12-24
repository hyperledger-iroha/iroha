//! When a provider's admission ends, it gets no new copy, no source bytes and no route.
//!
//! All three admissions end in the same second. Before that, the ledger orders a replacement
//! for a lost copy while the replacement provider is down, so the order is still open when the
//! admissions end. Nothing else changes at that moment: the permissions, reserves, capacity and
//! content all remain, and each refusal below was a success or an open obligation just before.
//!
//! Torii accepts no advert that outlives its admission, so the last route always ends first. The
//! route checks show that this holds and that no later advert brings a route back.

use super::{
    replacement::{
        ISSUER_PEER, LOSS_TICKET, Roles, accounts, ask_for_source, fail_repair, issuer_permission,
        lose_provider, open_repair, replacements, routed,
    },
    *,
};
use iroha_core::runtime::catalog::sorafs_reliability_genesis_parameter_v1;
use iroha_data_model::{
    isi::{SetParameter, sorafs::CompleteReplicationOrder},
    parameter::Parameter,
    sorafs::pin_registry::{ProviderIngestFinalizedAnchorV1, ReplicationOrderId},
};
use std::collections::BTreeSet;

/// Long enough to publish and to open the replacement, short enough to wait for.
const SHORT_ADMISSION_SECS: u64 = 900;
/// How long the restarted replacement provider gets to fetch bytes that it must not get.
const WORKER_QUIET: Duration = Duration::from_secs(20);

/// Whether the disk of `peer` holds a stored copy, whatever its gateway answers.
fn stores_copy(published: &PublishedNetwork, peer: usize) -> Result<bool> {
    let digest = published.manifest.digest()?.to_hex().to_string();
    Ok(published.providers[peer]
        .storage_dir
        .join("manifests")
        .join(digest)
        .try_exists()?)
}

/// Offer a new advert of `provider` to the discovery service of `peer`.
async fn offer_advert(
    published: &PublishedNetwork,
    peer: usize,
    provider: usize,
) -> Result<(reqwest::StatusCode, String)> {
    let issued = now()?;
    let advert = published.authority.sign_advert(
        provider,
        published.network.network_id(),
        issued,
        issued + wire::DEADLINE.as_secs(),
    )?;
    let response = published
        .http
        .post(format!(
            "{}{}",
            published.network.peers()[peer]
                .torii_url()
                .trim_end_matches('/'),
            iroha_torii_shared::route_catalog::sorafs::PROVIDER_ADVERT.path(),
        ))
        .header("Content-Type", "application/x-norito")
        .body(norito::encode_canonical(&advert)?)
        .send()
        .await?;
    let status = response.status();
    let body = wire::bytes(response, 4096).await?;
    Ok((status, String::from_utf8_lossy(&body).into_owned()))
}

/// The admissions have ended. `survivor` still holds the verified bytes, but its gateway does
/// not hand them out, no provider may copy them for the open order, and nobody is routed there.
async fn nothing_is_served(
    published: &PublishedNetwork,
    roles: Roles,
    order_id: [u8; 32],
) -> Result<()> {
    let retrieval = retrieve(published, roles.survivor).await?;
    let status = retrieval.status();
    let body = wire::bytes(retrieval, 65536).await?;
    ensure!(
        status == reqwest::StatusCode::PRECONDITION_FAILED
            && String::from_utf8_lossy(&body).contains("provider_not_admitted"),
        "the gateway of an unadmitted provider still answers: {status}: {}",
        body.escape_ascii()
    );
    let source = ask_for_source(published, roles.survivor, order_id, roles.spare).await?;
    ensure!(
        source == reqwest::StatusCode::FORBIDDEN,
        "an unadmitted provider was not refused the source: {source}"
    );
    for provider in [roles.lost, roles.survivor] {
        let (status, body) = offer_advert(published, roles.survivor, provider).await?;
        ensure!(
            status.is_client_error() && body.contains("admission"),
            "an advert without an admission was not refused for that reason: {status}: {body}"
        );
    }
    ensure!(
        routed(published, roles.survivor).await? == BTreeSet::new(),
        "a route outlived the admission of its provider"
    );
    Ok(())
}

async fn qualify_expiry(published: &mut PublishedNetwork) -> Result<()> {
    let roles = Roles::new(&published.assigned)?;
    let Roles {
        lost,
        survivor,
        spare,
    } = roles;
    let manifest = *published.manifest.digest()?.as_bytes();
    let operator = client(&published.network, ISSUER_PEER, &ALICE_KEYPAIR);
    let end = published.authority.admission_end(spare);
    ensure!((0..3).all(|provider| published.authority.admission_end(provider) == end));

    refresh_adverts(published).await?;
    ensure!(routed(published, survivor).await? == BTreeSet::from([lost, survivor]));
    // Three validators must stay up, so the lost provider is back before the spare stops.
    lose_provider(published, lost).await?;
    let spare_run = stop_provider(published, spare).await?;
    open_repair(published, lost).await?;
    fail_repair(published).await?;
    let planner = client(&published.network, survivor, &ALICE_KEYPAIR);
    let plan = read_on_dedicated_thread(move || {
        planner
            .client()
            .plan_sorafs_recovery(&RepairTicketId(LOSS_TICKET.into()), manifest)
    })
    .await?;
    ensure!(plan.provider_id == *published.providers[spare].id.as_bytes());
    submit_instruction(&operator, plan.instruction).await?;
    let order_id = ReplicationOrderV1::recovery_id(&manifest, LOSS_TICKET);
    timeout(wire::DEADLINE, async {
        while !ask_for_source(published, survivor, order_id, spare)
            .await?
            .is_success()
        {
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        Ok::<_, eyre::Report>(())
    })
    .await
    .wrap_err("the survivor never served the admitted replacement provider")??;
    let open = replacements(published, survivor).await?;
    ensure!(
        open.len() == 1 && open[0].state == "pending" && open[0].completed_by.is_empty(),
        "one open replacement expected: {open:?}"
    );
    let before = accounts(published, survivor).await?;
    check_payload(published, survivor).await?;
    ensure!(
        stores_copy(published, survivor)? && !stores_copy(published, spare)?,
        "only the survivor may store the content before the admissions end"
    );
    ensure!(
        routed(published, survivor).await? == BTreeSet::from([survivor]),
        "only the surviving copy may be routed while its admission lasts"
    );
    let ready = now()?;
    ensure!(
        ready + 5 < end,
        "setup outlasted the admissions by {} s; this run proves nothing about their end",
        (ready + 5).saturating_sub(end)
    );
    println!(
        "[sorafs-expiry] ready {} s before the admissions end",
        end - ready
    );
    ensure!(
        ask_for_source(published, survivor, order_id, spare)
            .await?
            .is_success(),
        "the source must be readable until the admission ends"
    );
    while now()? <= end {
        tokio::time::sleep(Duration::from_millis(500)).await;
    }

    nothing_is_served(published, roles, order_id).await?;
    // The replacement provider returns with its permission, reserve, capacity and open order.
    start_stopped_provider(published, spare, spare_run).await?;
    timeout(wire::DEADLINE, async {
        while replacements(published, spare).await? != open {
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        Ok::<_, eyre::Report>(())
    })
    .await
    .wrap_err("the restarted replacement provider never saw its open order")??;
    let quiet = Instant::now() + WORKER_QUIET;
    while Instant::now() < quiet {
        ensure!(
            replacements(published, spare).await? == open,
            "an unadmitted provider changed the open order"
        );
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    ensure!(
        stores_copy(published, survivor)? && !stores_copy(published, spare)?,
        "an unadmitted provider stored the content, or the only copy was removed"
    );
    // Its worker declines by itself. The ledger must not depend on that.
    let provider = &published.providers[spare];
    let completion = CompleteReplicationOrder::new(
        ReplicationOrderId::new(order_id),
        provider.id,
        // Certainly not later than the block that decides this, unlike the local clock.
        open[0].order.issued_at,
        provider.completion_authority().next,
        1,
        ProviderIngestFinalizedAnchorV1 {
            height: published.floor.height(),
            block_hash: *published.floor.block_hash().as_ref(),
        },
    );
    let refusal = submit_instruction(
        &client(&published.network, ISSUER_PEER, &provider.completion_key),
        completion,
    )
    .await
    .err()
    .ok_or_else(|| eyre!("the ledger accepted a copy from an unadmitted provider"))?;
    ensure!(
        format!("{refusal:?}").contains("no current native admission"),
        "the completion must fail for the ended admission: {refusal:?}"
    );

    // Capacity still covers the whole term, so only the admissions can prevent a placement.
    let retention = published.manifest.pin_policy.retention_epoch;
    ensure!(now()? < retention, "the declared capacity ended as well");
    let (unplaceable, _, _) = package(b"nobody may store this".to_vec(), 2, retention)?;
    let refusal = submit_instruction(
        &operator,
        RegisterPinManifest::new(norito::encode_canonical(&unplaceable)?, None, None),
    )
    .await
    .err()
    .ok_or_else(|| eyre!("the ledger sold storage on unadmitted providers"))?;
    ensure!(
        format!("{refusal:?}").contains("admitted, independent providers")
            && format!("{refusal:?}").contains("found 0"),
        "the placement must fail for the ended admissions: {refusal:?}"
    );

    // A cold start reads the same committed admissions.
    restart(published, survivor).await?;
    nothing_is_served(published, roles, order_id).await?;
    ensure!(
        replacements(published, survivor).await? == open
            && accounts(published, survivor).await? == before,
        "a refused operation changed an order, a fee or a reserve"
    );
    Ok(())
}

#[test]
fn four_peer_ended_admission_gets_no_copy_source_or_route() -> Result<()> {
    crate::sorafs_network::run("sorafs-expiry", || async {
        let rules =
            SetParameter::new(Parameter::Custom(sorafs_reliability_genesis_parameter_v1()?));
        let mut published = Box::pin(create_publication_network(
            |builder| {
                builder
                    .with_genesis_instruction(rules)
                    .with_genesis_instruction(Grant::account_permission(
                        issuer_permission(),
                        ALICE_ID.clone(),
                    ))
            },
            2,
            SHORT_ADMISSION_SECS,
            |_, _, _| {},
        ))
        .await?;
        qualify_expiry(&mut published)
            .await
            .wrap_err("end every provider admission")?;
        timeout(wire::DEADLINE, published.network.shutdown()).await?;
        Ok(())
    })
}
