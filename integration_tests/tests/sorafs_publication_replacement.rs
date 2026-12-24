//! One of two copies is lost for good and an independent provider replaces it exactly once.
//!
//! [`super::qualify_storage_lifecycle`] covers the other case, where a provider repairs the copy
//! it still owes. Here the disk is gone and the provider stops serving. An auditor finalizes the
//! failed repair, an operator has authorized a separate issuer for this copy, and the issuer
//! orders one replacement. The issuer, the replacement provider and the surviving provider each
//! go down once before the replacement is complete.

use super::*;
use base64::Engine as _;
use iroha::client::SorafsReplicationListFilter;
use iroha_core::runtime::catalog::sorafs_reliability_genesis_parameter_v1;
use iroha_crypto::Algorithm;
use iroha_data_model::{
    isi::{
        SetParameter,
        sorafs::{
            ApplySorafsRepairTaskAction, SorafsRepairClaimV1, SorafsRepairFailV1,
            SorafsRepairTaskActionV1,
        },
    },
    parameter::Parameter,
    query::{asset::prelude::FindAssetById, sorafs::prelude::FindSorafsReserveProviderById},
    sorafs::{
        moderation_ledger::REPAIR_LEDGER_MAX_LEASE_MS_V1,
        publication::SorafsAssignedSourceRequestV1, reserve::ReserveProviderAccountV1,
    },
    transaction::{FeeChargeKind, FeeChargeLimit, FeePaymentIntent},
};
use iroha_executor_data_model::permission::sorafs::CanIssueSorafsReplicationOrder;
use std::collections::BTreeSet;

pub(super) const LOSS_TICKET: &str = "REP-PUBLICATION-LOSS-1";
/// This validator stores nothing and runs the issuer.
pub(super) const ISSUER_PEER: usize = 3;
/// The issuer looks for work every second. This is how long a refusal must hold.
const ISSUER_QUIET: Duration = Duration::from_secs(8);

fn issuer_key() -> KeyPair {
    KeyPair::from_seed(vec![0x9C; 32], Algorithm::Ed25519)
}

fn issuer_id() -> AccountId {
    AccountId::new(issuer_key().public_key().clone())
}

pub(super) fn issuer_permission() -> Permission {
    Permission::from(CanIssueSorafsReplicationOrder)
}

/// The three providers by what happens to them.
#[derive(Clone, Copy)]
pub(super) struct Roles {
    /// Received the publisher's bytes and loses its disk.
    pub(super) lost: usize,
    /// Copied the bytes from `lost` before the loss. The only remaining source.
    pub(super) survivor: usize,
    /// Holds no copy until the replacement completes.
    pub(super) spare: usize,
}

impl Roles {
    pub(super) fn new(assigned: &[usize]) -> Result<Self> {
        let [lost, survivor] = *assigned else {
            return Err(eyre!("this scenario needs exactly two copies"));
        };
        let spare = (0..3)
            .find(|peer| !assigned.contains(peer))
            .ok_or_else(|| eyre!("this scenario needs a provider without a copy"))?;
        Ok(Self {
            lost,
            survivor,
            spare,
        })
    }
}

/// One replication order as a storage gateway lists it from committed state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ListedOrder {
    issued_by: String,
    pub(super) state: String,
    pub(super) order: ReplicationOrderV1,
    pub(super) completed_by: Vec<([u8; 32], String)>,
}

fn listed_order(value: &norito::json::Value) -> Result<ListedOrder> {
    let text = |value: &norito::json::Value| {
        value
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| eyre!("the order listing omitted a field"))
    };
    let canonical =
        base64::engine::general_purpose::STANDARD.decode(text(&value["canonical_order_b64"])?)?;
    let completed_by = value["provider_completions"]
        .as_array()
        .ok_or_else(|| eyre!("the order listing omitted its completions"))?
        .iter()
        .map(|completion| {
            let mut provider = [0; 32];
            hex::decode_to_slice(text(&completion["provider_hex"])?, &mut provider)?;
            Ok((provider, text(&completion["completed_by"])?))
        })
        .collect::<Result<_>>()?;
    Ok(ListedOrder {
        issued_by: text(&value["issued_by"])?,
        state: text(&value["status"]["state"])?,
        order: wire::decode(&canonical, 256 << 10)?,
        completed_by,
    })
}

/// Every replication order of the published manifest, read from `peer`.
async fn orders(published: &PublishedNetwork, peer: usize) -> Result<Vec<ListedOrder>> {
    let reader = client(&published.network, peer, &ALICE_KEYPAIR);
    let digest = published.manifest.digest()?.to_hex().to_string();
    let body = read_on_dedicated_thread(move || {
        let response =
            reader
                .client()
                .get_sorafs_replication_orders(&SorafsReplicationListFilter {
                    limit: None,
                    offset: None,
                    status: None,
                    manifest_digest: Some(&digest),
                })?;
        ensure!(
            response.status().is_success(),
            "order listing refused: {}",
            response.status()
        );
        Ok(response.into_body())
    })
    .await?;
    let page: norito::json::Value = norito::json::from_slice(&body)?;
    let listed = page["replication_orders"]
        .as_array()
        .ok_or_else(|| eyre!("the order listing has no orders"))?
        .iter()
        .map(listed_order)
        .collect::<Result<Vec<_>>>()?;
    ensure!(
        page["total_count"].as_u64() == Some(listed.len() as u64),
        "the order listing is incomplete"
    );
    Ok(listed)
}

/// The replacement orders, after checking that the original placement is still there once.
pub(super) async fn replacements(
    published: &PublishedNetwork,
    peer: usize,
) -> Result<Vec<ListedOrder>> {
    let (originals, replacements): (Vec<_>, Vec<_>) = orders(published, peer)
        .await?
        .into_iter()
        .partition(|listed| listed.order.recovery_ticket().is_none());
    ensure!(
        originals.len() == 1 && originals[0].state == "completed",
        "the original placement changed: {originals:?}"
    );
    Ok(replacements)
}

fn routing_peer(published: &PublishedNetwork, provider: usize) -> Result<String> {
    // A CIDv1 of the libp2p key: codec 0x72, identity multihash, Ed25519 key protobuf.
    let mut identity = vec![1, 0x72, 0x00, 0x24, 0x08, 0x01, 0x12, 0x20];
    identity.extend(published.authority.advert_public_key(provider)?);
    Ok(cid(&identity))
}

/// The providers that `peer` currently routes the published content to.
pub(super) async fn routed(published: &PublishedNetwork, peer: usize) -> Result<BTreeSet<usize>> {
    let names = (0..3)
        .map(|provider| routing_peer(published, provider))
        .collect::<Result<Vec<_>>>()?;
    let url = format!(
        "{}/routing/v1/providers/{}",
        published.network.peers()[peer]
            .torii_url()
            .trim_end_matches('/'),
        cid(&published.manifest.root_cid)
    );
    let mut refusal = String::new();
    timeout(wire::DEADLINE, async {
        loop {
            let response = published
                .http
                .get(&url)
                .header("Accept", "application/json")
                .send()
                .await?;
            if response.status() == reqwest::StatusCode::SERVICE_UNAVAILABLE
                || response.status() == reqwest::StatusCode::TOO_MANY_REQUESTS
            {
                let status = response.status();
                let body = wire::bytes(response, 4096).await?;
                refusal = format!("{status}: {}", String::from_utf8_lossy(&body));
                tokio::time::sleep(Duration::from_millis(250)).await;
                continue;
            }
            ensure!(
                response.status().is_success(),
                "routing lookup failed: {}",
                response.status()
            );
            let answer: norito::json::Value =
                norito::json::from_slice(&wire::bytes(response, 1 << 20).await?)?;
            return answer["Providers"]
                .as_array()
                .ok_or_else(|| eyre!("the routing answer has no provider list"))?
                .iter()
                .map(|entry| {
                    names
                        .iter()
                        .position(|name| entry["ID"].as_str() == Some(name))
                        .ok_or_else(|| eyre!("the routing answer names an unknown provider"))
                })
                .collect();
        }
    })
    .await
    .wrap_err_with(|| format!("routing did not answer; last refusal: {refusal}"))?
}

async fn balance(
    published: &PublishedNetwork,
    peer: usize,
    asset: AssetDefinitionId,
    account: AccountId,
) -> Result<Quantity> {
    let reader = client(&published.network, peer, &ALICE_KEYPAIR);
    read_on_dedicated_thread(move || {
        Ok(reader
            .client()
            .query_single(FindAssetById::new(AssetId::of(asset, account)))?
            .value()
            .clone())
    })
    .await
}

async fn reserve(
    published: &PublishedNetwork,
    peer: usize,
    provider: usize,
) -> Result<ReserveProviderAccountV1> {
    let reader = client(&published.network, peer, &ALICE_KEYPAIR);
    let provider = published.providers[provider].id;
    read_on_dedicated_thread(move || {
        Ok(reader
            .client()
            .query_single(FindSorafsReserveProviderById::new(provider))?)
    })
    .await
}

/// Everything a replacement must not charge again.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Accounts {
    pin_fee_treasury: Quantity,
    publisher: Quantity,
    reserves: Vec<ReserveProviderAccountV1>,
}

pub(super) async fn accounts(published: &PublishedNetwork, peer: usize) -> Result<Accounts> {
    let asset = publication_asset()?;
    let mut reserves = Vec::new();
    for provider in 0..3 {
        reserves.push(reserve(published, peer, provider).await?);
    }
    Ok(Accounts {
        pin_fee_treasury: balance(published, peer, asset.clone(), BOB_ID.clone()).await?,
        publisher: balance(published, peer, asset, ALICE_ID.clone()).await?,
        reserves,
    })
}

/// Authorize the issuer for this one copy and restart its node with that configuration.
async fn authorize_issuer(
    published: &mut PublishedNetwork,
    lost: usize,
    fee_asset: AssetDefinitionId,
) -> Result<()> {
    let directory = published
        .runtime_directory
        .path()
        .canonicalize()?
        .join("recovery-issuer");
    let credential = super::super::sorafs_publication_config::credential(
        &directory,
        "issuer.key",
        &issuer_key(),
    )?;
    let journal = directory.join("journal");
    fs::create_dir(&journal)?;
    fs::set_permissions(&journal, fs::Permissions::from_mode(0o700))?;
    let fee = FeePaymentIntent::authority(
        vec![FeeChargeLimit {
            kind: FeeChargeKind::Nexus,
            asset_definition_id: fee_asset,
            max_amount: Quantity::from(1_000_u32),
        }],
        None,
    );
    let from = now()? * 1_000;
    let copy = format!(
        "{}/{}",
        published.manifest.digest()?.to_hex(),
        hex::encode(published.providers[lost].id.as_bytes())
    );
    let mut layer = published.layers[ISSUER_PEER].clone();
    for (field, value) in [
        ("authority", issuer_id().to_string().into()),
        ("credential", credential.display().to_string().into()),
        ("journal_dir", journal.display().to_string().into()),
        ("copies", vec![toml::Value::String(copy)].into()),
        ("valid_from_unix_ms", i64::try_from(from)?.into()),
        (
            "valid_until_unix_ms",
            i64::try_from(from + 86_400_000)?.into(),
        ),
        ("interval_secs", 1_i64.into()),
        ("fee_payment_json", norito::json::to_json(&fee)?.into()),
    ] {
        let value: toml::Value = value;
        set(&mut layer, &["sorafs", "repair", "recovery", field], value);
    }
    published.layers[ISSUER_PEER] = layer;
    restart(published, ISSUER_PEER).await
}

/// Destroy the provider's disk. Its validator keeps running without the storage service, so no
/// repair worker of the provider acts on the lost copy either.
pub(super) async fn lose_provider(published: &mut PublishedNetwork, lost: usize) -> Result<()> {
    let prior = stop_provider(published, lost).await?;
    fs::remove_dir_all(&published.providers[lost].storage_dir)?;
    let mut layer = toml::Table::new();
    for section in ["kura", "nexus"] {
        layer.insert(section.into(), published.layers[lost][section].clone());
    }
    set(&mut layer, &["sorafs", "storage", "enabled"], false);
    published.layers[lost] = layer;
    start_stopped_provider(published, lost, prior).await
}

async fn act_on_repair(
    published: &PublishedNetwork,
    revision: u64,
    action: SorafsRepairTaskActionV1,
) -> Result<()> {
    submit_instruction(
        &client(&published.network, ISSUER_PEER, &ALICE_KEYPAIR),
        ApplySorafsRepairTaskAction::new(LOSS_TICKET.into(), revision, action),
    )
    .await?;
    Ok(())
}

/// Report the loss and claim its repair. The outcome is still open.
pub(super) async fn open_repair(published: &PublishedNetwork, lost: usize) -> Result<()> {
    let report = RepairReportV1 {
        version: REPAIR_REPORT_VERSION_V1,
        ticket_id: RepairTicketId(LOSS_TICKET.into()),
        auditor_account: ALICE_ID.to_string(),
        submitted_at_unix: now()?,
        evidence: RepairEvidenceV1 {
            version: REPAIR_EVIDENCE_VERSION_V1,
            manifest_digest: *published.manifest.digest()?.as_bytes(),
            provider_id: *published.providers[lost].id.as_bytes(),
            por_history_id: None,
            cause: RepairCauseV1::Manual(RepairManualCauseV1 {
                reason: "the provider lost its disk".into(),
            }),
            evidence_json: None,
            notes: None,
        },
        notes: None,
    };
    submit_instruction(
        &client(&published.network, ISSUER_PEER, &ALICE_KEYPAIR),
        SubmitSorafsRepairTask::new([0xD8; 32], norito::encode_canonical(&report)?),
    )
    .await?;
    act_on_repair(
        published,
        1,
        SorafsRepairTaskActionV1::Claim(SorafsRepairClaimV1 {
            lease_duration_ms: REPAIR_LEDGER_MAX_LEASE_MS_V1,
            idempotency_key: "loss-claim".into(),
        }),
    )
    .await
}

/// Finalize the failure of the claimed repair. This instruction orders no replacement.
pub(super) async fn fail_repair(published: &PublishedNetwork) -> Result<()> {
    act_on_repair(
        published,
        2,
        SorafsRepairTaskActionV1::Fail(SorafsRepairFailV1 {
            lease_generation: 1,
            failure_digest: *blake3::hash(b"disk destroyed").as_bytes(),
            idempotency_key: "loss-fail".into(),
        }),
    )
    .await?;
    let reader = client(&published.network, ISSUER_PEER, &ALICE_KEYPAIR);
    let task = read_on_dedicated_thread(move || {
        Ok(reader
            .client()
            .query_single(FindSorafsRepairTask::new(LOSS_TICKET.into(), None))?)
    })
    .await?
    .task;
    ensure!(
        matches!(
            task.terminal_outcome.as_ref().map(|outcome| &outcome.kind),
            Some(RepairLedgerTerminalKindV1::Failed(_))
        ),
        "the repair must end as failed: {task:?}"
    );
    Ok(())
}

/// Hold for several issuer checks and require that nothing was ordered.
async fn nothing_is_ordered(published: &PublishedNetwork, peer: usize, why: &str) -> Result<()> {
    let end = Instant::now() + ISSUER_QUIET;
    while Instant::now() < end {
        ensure!(
            replacements(published, peer).await?.is_empty(),
            "a replacement was ordered although {why}"
        );
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    Ok(())
}

/// Ask the survivor for the content under the replacement order, as `requester`.
pub(super) async fn ask_for_source(
    published: &PublishedNetwork,
    survivor: usize,
    order_id: [u8; 32],
    requester: usize,
) -> Result<reqwest::StatusCode> {
    let request = SorafsAssignedSourceRequestV1 {
        target_provider: *published.providers[requester].id.as_bytes(),
        source_provider: *published.providers[survivor].id.as_bytes(),
        order_id,
        assignment_revision: 1,
        manifest_digest: *published.manifest.digest()?.as_bytes(),
        chunk_index: None,
        floor_height: published.floor.height(),
        floor_block_hash: *published.floor.block_hash().as_ref(),
    };
    let response = wire::post(
        &published.http,
        &published.network.network_id(),
        &published.network.peers()[survivor].torii_url(),
        &published.providers[requester].completion_key,
        "v1/sorafs/provider/source",
        norito::encode_canonical(&request)?,
    )
    .await?;
    Ok(response.status())
}

/// The open replacement order lets the spare read the survivor's copy, and nobody else.
async fn only_the_spare_may_read_the_source(
    published: &PublishedNetwork,
    roles: Roles,
    order_id: [u8; 32],
) -> Result<()> {
    let Roles {
        lost,
        survivor,
        spare,
    } = roles;
    // The survivor just started and may not know the order yet. The request of the spare shows
    // when it does, and that a refusal of the same request is about who sends it.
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
    .wrap_err("the survivor never served the replacement provider")??;
    let stolen = ask_for_source(published, survivor, order_id, lost).await?;
    ensure!(
        stolen == reqwest::StatusCode::FORBIDDEN,
        "the lost provider used the replacement order: {stolen}"
    );
    ensure!(
        ask_for_source(published, survivor, order_id, spare)
            .await?
            .is_success(),
        "the order closed before the lost provider was refused"
    );
    Ok(())
}

async fn qualify_replacement(published: &mut PublishedNetwork) -> Result<()> {
    let roles = Roles::new(&published.assigned)?;
    let Roles {
        lost,
        survivor,
        spare,
    } = roles;
    let manifest = *published.manifest.digest()?.as_bytes();
    let spare_id = *published.providers[spare].id.as_bytes();
    let governor = client(&published.network, ISSUER_PEER, &ALICE_KEYPAIR);
    let fee_asset =
        iroha_genesis::signed_genesis_root_fee_policy(&published.network.genesis().0)?.fee_asset_id;
    submit_instruction(
        &governor,
        Transfer::asset_quantity(
            AssetId::of(fee_asset.clone(), ALICE_ID.clone()),
            10_000_u32,
            issuer_id(),
        ),
    )
    .await?;
    let funded = balance(published, ISSUER_PEER, fee_asset.clone(), issuer_id()).await?;

    // Both assigned providers serve the bytes and only they are routed.
    refresh_adverts(published).await?;
    for peer in [lost, survivor] {
        check_payload(published, peer).await?;
        ensure!(routed(published, peer).await? == BTreeSet::from([lost, survivor]));
    }
    ensure!(
        !retrieve(published, spare).await?.status().is_success(),
        "the spare must not hold a copy yet"
    );

    // The operator authorizes this exact copy, and the issuer has its permission. An open
    // repair is still no reason to order anything.
    authorize_issuer(published, lost, fee_asset.clone()).await?;
    submit_instruction(
        &governor,
        Grant::account_permission(issuer_permission(), issuer_id()),
    )
    .await?;
    lose_provider(published, lost).await?;
    ensure!(
        !retrieve(published, lost).await?.status().is_success(),
        "the lost provider still serves the content"
    );
    check_payload(published, survivor).await?;
    let before = accounts(published, spare).await?;
    open_repair(published, lost).await?;
    nothing_is_ordered(published, spare, "the repair has not failed").await?;

    // A revoked permission is no permission, whatever the node configuration says.
    submit_instruction(
        &governor,
        Revoke::account_permission(issuer_permission(), issuer_id()),
    )
    .await?;
    // From here on the only source is unreachable, so nothing can complete early.
    let survivor_run = stop_provider(published, survivor).await?;
    fail_repair(published).await?;
    nothing_is_ordered(published, spare, "its issuer has no permission").await?;
    ensure!(
        balance(published, spare, fee_asset.clone(), issuer_id()).await? == funded,
        "the issuer paid although it could not order anything"
    );
    let ticket = RepairTicketId(LOSS_TICKET.into());
    let plan = |key: KeyPair| {
        let planner = client(&published.network, spare, &key);
        let ticket = ticket.clone();
        read_on_dedicated_thread(move || planner.client().plan_sorafs_recovery(&ticket, manifest))
    };
    let refusal = plan(issuer_key())
        .await
        .err()
        .ok_or_else(|| eyre!("an account without permission planned a replacement"))?;
    ensure!(
        format!("{refusal:?}").contains("HTTP 409"),
        "planning must fail for the missing permission: {refusal:?}"
    );
    // A second authorized operator prepares the same replacement by hand and submits it later.
    let competing = plan(ALICE_KEYPAIR.clone()).await?;
    ensure!(
        competing.provider_id == spare_id,
        "planning chose a provider that already held a copy"
    );

    submit_instruction(
        &governor,
        Grant::account_permission(issuer_permission(), issuer_id()),
    )
    .await?;
    let issued = timeout(wire::DEADLINE, async {
        loop {
            if let Some(order) = replacements(published, spare).await?.pop() {
                return Ok::<_, eyre::Report>(order);
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    })
    .await
    .wrap_err("the authorized issuer ordered no replacement")??;
    ensure!(
        issued.issued_by == issuer_id().to_string()
            && issued.state == "pending"
            && issued.completed_by.is_empty()
            && issued.order.order_id == ReplicationOrderV1::recovery_id(&manifest, LOSS_TICKET)
            && issued.order.recovery_ticket() == Some(LOSS_TICKET)
            && issued.order.target_replicas == 1
            && issued
                .order
                .assignments
                .iter()
                .map(|slot| slot.provider_id)
                .eq([spare_id]),
        "unexpected replacement order: {issued:?}"
    );
    let paid = balance(published, spare, fee_asset.clone(), issuer_id()).await?;
    ensure!(paid < funded, "the replacement order was not paid for");

    // Restart the issuer, then the replacement provider, while the order is outstanding.
    restart(published, ISSUER_PEER).await?;
    restart(published, spare).await?;
    refresh_network_adverts(
        &published.http,
        &published.network,
        &published.authority,
        &[spare],
    )
    .await?;
    let end = Instant::now() + ISSUER_QUIET;
    while Instant::now() < end {
        ensure!(
            replacements(published, spare).await? == [issued.clone()],
            "a restart changed or repeated the replacement order"
        );
        ensure!(
            routed(published, spare).await? == BTreeSet::from([survivor]),
            "only the surviving copy may be routed before the replacement completes"
        );
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    ensure!(
        balance(published, spare, fee_asset.clone(), issuer_id()).await? == paid,
        "the restarted issuer paid for another transaction"
    );
    let duplicate = submit_instruction(
        &client(&published.network, ISSUER_PEER, &ALICE_KEYPAIR),
        competing.instruction,
    )
    .await
    .err()
    .ok_or_else(|| eyre!("a second order for the same loss was accepted"))?;
    ensure!(
        format!("{duplicate:?}").contains("already exists"),
        "the second order must fail because the first exists: {duplicate:?}"
    );

    // The authenticated survivor returns. Its bytes are all the replacement needs. The spare is
    // down for the first moments, so the order stays open while others ask for its source.
    let spare_run = stop_provider(published, spare).await?;
    start_stopped_provider(published, survivor, survivor_run).await?;
    only_the_spare_may_read_the_source(published, roles, issued.order.order_id).await?;
    start_stopped_provider(published, spare, spare_run).await?;
    let completed = timeout(Duration::from_secs(600), async {
        let mut adverts_until = Instant::now();
        loop {
            // An advert lasts nine minutes. A spare that is absent only because its advert
            // expired would prove nothing.
            if Instant::now() >= adverts_until {
                refresh_network_adverts(
                    &published.http,
                    &published.network,
                    &published.authority,
                    &[spare],
                )
                .await?;
                adverts_until = Instant::now() + Duration::from_secs(200);
            }
            // Read the route first: a routed spare must already be complete.
            let served = routed(published, spare).await?;
            let order = replacements(published, spare).await?;
            ensure!(order.len() == 1 && !served.contains(&lost));
            if order[0].state == "completed" {
                return Ok::<_, eyre::Report>(order);
            }
            ensure!(
                order[0].state == "pending" && !served.contains(&spare),
                "the replacement was routed before it completed: {order:?}"
            );
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    })
    .await
    .wrap_err("the replacement did not complete")??;
    ensure!(
        completed[0].order == issued.order
            && completed[0].completed_by
                == [(
                    spare_id,
                    published.providers[spare].completion_signer().to_string()
                )],
        "the replacement must be completed once by its own signer: {completed:?}"
    );

    // The survivor may apply the completing block a moment later than the spare.
    timeout(wire::DEADLINE, async {
        while replacements(published, survivor).await? != completed {
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        Ok::<_, eyre::Report>(())
    })
    .await
    .wrap_err("the survivor never listed the completed replacement")??;
    refresh_network_adverts(
        &published.http,
        &published.network,
        &published.authority,
        &[survivor, spare],
    )
    .await?;
    for peer in [survivor, spare] {
        ensure!(
            routed(published, peer).await? == BTreeSet::from([survivor, spare]),
            "both live copies and nothing else must be routed"
        );
        check_payload(published, peer).await?;
        ensure!(
            replacements(published, peer).await? == completed,
            "the gateways disagree about the replacement"
        );
    }
    // The spare serves its own verified copy, also after a cold start and without the source.
    let survivor_run = stop_provider(published, survivor).await?;
    check_payload(published, spare).await?;
    start_stopped_provider(published, survivor, survivor_run).await?;
    restart(published, spare).await?;
    check_payload(published, spare).await?;
    restart(published, ISSUER_PEER).await?;
    tokio::time::sleep(ISSUER_QUIET).await;
    ensure!(
        replacements(published, spare).await? == completed,
        "a completed replacement was issued or completed again"
    );
    ensure!(
        accounts(published, spare).await? == before,
        "the replacement charged a pin fee or a reserve again"
    );
    ensure!(
        balance(published, spare, fee_asset, issuer_id()).await? == paid,
        "the issuer paid for more than one order"
    );
    Ok(())
}

#[test]
fn roles_need_two_copies_and_a_spare() {
    let roles = Roles::new(&[0, 2]).unwrap();
    assert_eq!((roles.lost, roles.survivor, roles.spare), (0, 2, 1));
    assert!(Roles::new(&[0, 1, 2]).is_err());
    assert!(Roles::new(&[1]).is_err());
}

#[test]
fn four_peer_lost_copy_is_replaced_once_across_restarts() -> Result<()> {
    crate::sorafs_network::run("sorafs-replacement", || async {
        let rules =
            SetParameter::new(Parameter::Custom(sorafs_reliability_genesis_parameter_v1()?));
        let mut published = Box::pin(create_publication_network(
            |builder| {
                builder
                    .with_genesis_instruction(rules)
                    .with_genesis_instruction(Register::account(Account::new(issuer_id())))
                    .with_genesis_instruction(Grant::account_permission(
                        issuer_permission(),
                        ALICE_ID.clone(),
                    ))
            },
            2,
            ADMISSION_SECS,
            |_, _, _| {},
        ))
        .await?;
        qualify_replacement(&mut published)
            .await
            .wrap_err("replace a permanently lost copy")?;
        timeout(wire::DEADLINE, published.network.shutdown()).await?;
        for peer in published.network.all_peers() {
            ensure!(
                !peer.is_running() && peer.process_id().await.is_none(),
                "a validator process survived teardown"
            );
        }
        Ok(())
    })
}
