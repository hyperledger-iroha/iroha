//! Authenticate the receiver's remaining return allowance at a quiescent native tip.

use super::*;
use iroha::client::{
    VerifiedPaymentReceipt, canonical_network_request_signature_message,
    canonical_request_account_header_value, canonical_request_signature_header_value,
};
use iroha_crypto::Hash;
use iroha_data_model::{
    asset::AssetValue,
    block::consensus::SumeragiRootScope,
    isi::{NativePaymentReturnLink, SettlementDetails},
};
use iroha_test_network::NetworkPeer;
use iroha_test_samples::ALICE_KEYPAIR;
use iroha_torii_shared::resource_names_state::{
    NATIVE_RESOURCE_NAMES_STATE_MAX_BYTES_V1, NATIVE_RESOURCE_NAMES_STATE_ROUTE_PREFIX_V1,
    NativeResourceNamesStateV1, decode_unverified_native_resource_names_state_v1,
};
use std::sync::atomic::{AtomicU64, Ordering};

// Use the disposable network's existing ledger reader. Only this loopback test
// sends signed requests over HTTP. Neither payment party needs a ledger grant.
async fn read_cut(
    network: &Network,
    peer: &NetworkPeer,
    http: &reqwest::Client,
) -> Result<NativeResourceNamesStateV1> {
    static NONCE: AtomicU64 = AtomicU64::new(0);
    loop {
        let timestamp: u64 = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_millis()
            .try_into()?;
        let nonce = format!(
            "payment-allowance-{timestamp}-{}",
            NONCE.fetch_add(1, Ordering::Relaxed)
        );
        let challenge: [u8; 32] = Sha256::digest(nonce.as_bytes()).into();
        let challenge_hex = hex::encode(challenge);
        let url: reqwest::Url = format!(
            "{}{NATIVE_RESOURCE_NAMES_STATE_ROUTE_PREFIX_V1}{challenge_hex}",
            peer.torii_url().trim_end_matches('/')
        )
        .parse()?;
        let message = canonical_network_request_signature_message(
            &network.network_id(),
            &reqwest::Method::GET,
            &url,
            &[],
            timestamp,
            &nonce,
        )?;
        let signature = iroha_crypto::Signature::new(ALICE_KEYPAIR.private_key(), &message);
        let mut response = http
            .get(url)
            .header("Accept", "application/x-norito")
            .header("X-Iroha-Finality-Challenge", challenge_hex)
            .header(
                "x-iroha-account",
                canonical_request_account_header_value(&ALICE_ID)?,
            )
            .header(
                "x-iroha-signature",
                canonical_request_signature_header_value(&signature)?,
            )
            .header("x-iroha-timestamp-ms", timestamp.to_string())
            .header("x-iroha-nonce", nonce)
            .timeout(Duration::from_secs(30))
            .send()
            .await?;
        if matches!(
            response.status(),
            reqwest::StatusCode::TOO_MANY_REQUESTS | reqwest::StatusCode::SERVICE_UNAVAILABLE
        ) {
            let delay = response
                .headers()
                .get(reqwest::header::RETRY_AFTER)
                .and_then(|value| value.to_str().ok())
                .and_then(|value| value.parse::<u64>().ok())
                .unwrap_or(1);
            tokio::time::sleep(Duration::from_secs(delay.clamp(1, 60))).await;
            continue;
        }
        ensure!(
            response.status() == reqwest::StatusCode::OK,
            "signed World read failed with {}",
            response.status()
        );
        ensure!(
            response
                .headers()
                .get_all(reqwest::header::CONTENT_TYPE)
                .iter()
                .map(|value| value.as_bytes())
                .eq([b"application/x-norito".as_slice()])
        );
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            ensure!(
                bytes
                    .len()
                    .checked_add(chunk.len())
                    .is_some_and(|len| len <= NATIVE_RESOURCE_NAMES_STATE_MAX_BYTES_V1)
            );
            bytes.extend_from_slice(&chunk);
        }
        let cut = decode_unverified_native_resource_names_state_v1(&bytes)?;
        ensure!(
            cut.attestation.body.challenge == challenge
                && cut.attestation.body.network_id == network.network_id()
                && cut.attestation.body.node_id == peer.id(),
            "World read must bind the selected node, network and fresh challenge"
        );
        cut.attestation.verify(SumeragiRootScope::Global.into())?;
        return Ok(cut);
    }
}

/// Compare the exact native allowance preimage and balances against all four signed Worlds.
pub(super) async fn audit(
    network: &Network,
    original: &VerifiedPaymentReceipt,
    height: u64,
    remaining: u32,
    receiver_fee_funded: bool,
) -> Result<Hash> {
    ensure!(network.validators().len() == 4);
    let receiver_fees = match (height, receiver_fee_funded) {
        (2, false) if remaining == 250_000 => 0_u32,
        (2, true) if remaining == 250_000 => 100,
        (3, true) if remaining < 250_000 => 99,
        _ => return Err(eyre!("unexpected payment or return funding at H{height}")),
    };
    ensure!(original.network() == network.network_id() && original.settlement().block_height == 2);
    let SettlementDetails::Atomic(details) = &original.settlement().details else {
        return Err(eyre!("original payment must be atomic"));
    };
    let [paid] = details.movements.as_slice() else {
        return Err(eyre!("one original payment required"));
    };
    ensure!(paid.quantity == Quantity::from(250_000_u32));
    let key = NativePaymentReturnLink::allowance_path(details.intent_hash);
    let expected =
        norito::encode_canonical(&(original.transaction_hash(), Quantity::from(remaining)))?;
    let (wire, trust) = pins(network)?;
    let http = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    let mut context = None;
    for peer in network.validators() {
        let cut =
            tokio::time::timeout(Duration::from_secs(60), read_cut(network, peer, &http)).await??;
        let body = &cut.attestation.body;
        ensure!(body.status.committed_height == height && body.status.applied_height == height);
        let mut trusted = verifier(&wire, &trust)?;
        trusted.verify(&body.genesis_finality_proof)?;
        let client = peer.client();
        let payment = if height == 2 {
            trusted.verify(&body.finality_proof)?
        } else {
            let proof = client
                .client()
                .get_sumeragi_finality_proof_async(
                    NonZeroU64::new(2).unwrap(),
                    SumeragiRootScope::Global,
                )
                .await?;
            trusted.verify(&proof)?
        };
        ensure!(payment.context_id() == original.context_id());
        payment.verify_committed_transaction(&network.network_id(), original.evidence())?;
        let tip = if height == 2 {
            payment
        } else {
            trusted.verify(&body.finality_proof)?
        };
        ensure!(context.is_none_or(|prior| prior == tip.context_id()));
        context = Some(tip.context_id());
        let world = cut.world_snapshot.authenticate(&tip)?;
        ensure!(
            world.schema_hash()
                == iroha_core::state::State::native_world_schema_hash_v1().map_err(|e| eyre!(e))?
        );
        world.verify_table_value("world.smart_contract_state", &key, &expected)?;
        world.verify_table_value(
            "world.settlement_receipts",
            original.settlement_id(),
            original.settlement(),
        )?;
        // The payer and sink start with 100 each. Only return fixtures fund
        // the receiver, and each successful carrier burns its own unit.
        for (definition, units) in [
            (fee_asset(), 99 + 100 + receiver_fees),
            (principal(), 1_000_000),
        ] {
            let supply = client
                .account_client()
                .query_single(FindAssetDefinitionById::new(definition.clone()))
                .await?;
            world.verify_table_value("world.asset_definitions", &definition, &supply)?;
            ensure!(supply.total_quantity() == &Quantity::from(units));
        }
        for (asset, units) in [
            (paid.source.clone(), 1_000_000 - remaining),
            (paid.destination.clone(), remaining),
            (AssetId::of(fee_asset(), paid.source.account().clone()), 99),
            (
                AssetId::of(fee_asset(), paid.destination.account().clone()),
                receiver_fees,
            ),
            (AssetId::of(fee_asset(), ALICE_ID.clone()), 100),
        ] {
            if units == 0 {
                world.verify_asset_absent(&asset)?;
            } else {
                world.verify_table_value(
                    "world.assets",
                    &asset,
                    &AssetValue::new(Quantity::from(units)),
                )?;
            }
        }
    }
    context.ok_or_else(|| eyre!("no validator authenticated a return allowance"))
}
