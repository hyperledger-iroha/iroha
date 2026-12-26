//! Aggregated DA integration tests.
#[path = "da/admission.rs"]
pub(super) mod admission;
#[path = "da/pdp_potr_simulation.rs"]
mod pdp_potr_simulation;
#[path = "da/replication_policy.rs"]
mod replication_policy;

use std::collections::BTreeSet;

use eyre::{Result, ensure};
use iroha_config::parameters::defaults::torii;
use iroha_data_model::{isi::SetParameter, parameter::Parameter, transaction::FeePaymentIntent};
use iroha_test_network::{Network, read_on_dedicated_thread};

/// Install a single producer/epoch scope through an ordinary authorized transaction.
pub(super) async fn install(network: &Network, epoch: u64) -> Result<()> {
    // Config layers are shared. Leave DA paths relative to each daemon's working
    // directory so each Torii retains its own journal writer and receipt spool.
    let mut stores = BTreeSet::new();
    for peer in network.peers() {
        let root = network.env_dir().join(peer.mnemonic());
        let replay = root.join(torii::da_replay_cache_store_dir());
        let journal = replay.join("replay_cursors.journal");
        ensure!(
            journal.symlink_metadata()?.is_file(),
            "expected the peer's replay journal at {}",
            journal.display(),
        );
        for store in [replay, root.join(torii::da_manifest_store_dir())] {
            ensure!(
                store.symlink_metadata()?.is_dir() && stores.insert(store.canonicalize()?),
                "DA store must be a distinct peer directory at {}",
                store.display(),
            );
        }
    }
    let client = network.client();
    // The synchronous SDK must run on a thread with no inherited Tokio runtime.
    let height = read_on_dedicated_thread(move || {
        let status = client.client().get_lane_lifecycle_status()?;
        let policy = admission::policy_for(status, client.client().account().clone(), epoch)?;
        client.submit(
            SetParameter::new(Parameter::Custom(policy.into_custom_parameter())),
            FeePaymentIntent::authority(Vec::new(), None),
        )?;
        Ok(client.client().get_sumeragi_status()?.committed_height)
    })
    .await?;
    network.ensure_blocks(height).await?;
    Ok(())
}

/// Sign the exact body sent by the producer, including the key behind its account commitment.
pub(super) fn signed_ingest_post(
    http: &reqwest::Client,
    url: &reqwest::Url,
    network_id: &iroha_data_model::NetworkId,
    owner: &iroha_data_model::account::AccountId,
    body: Vec<u8>,
    nonce: &str,
) -> Result<reqwest::RequestBuilder> {
    use iroha::client::{
        canonical_network_request_signature_message, canonical_request_account_header_value,
        canonical_request_public_key_header_value, canonical_request_signature_header_value,
        canonical_request_timestamp_header_value,
    };
    use iroha_test_samples::ALICE_KEYPAIR;
    use iroha_torii::{
        HEADER_ACCOUNT, HEADER_NONCE, HEADER_PUBLIC_KEY, HEADER_SIGNATURE, HEADER_TIMESTAMP_MS,
    };
    use std::time::{SystemTime, UNIX_EPOCH};

    let timestamp_ms = u64::try_from(SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis())?;
    let message = canonical_network_request_signature_message(
        network_id,
        &iroha::http::Method::POST,
        url,
        &body,
        timestamp_ms,
        nonce,
    )?;
    let signature = iroha_crypto::Signature::try_new(ALICE_KEYPAIR.private_key(), &message)?;
    Ok(http
        .post(url.clone())
        .header("Content-Type", "application/json")
        .header("Accept", "application/json")
        .header(
            HEADER_ACCOUNT,
            canonical_request_account_header_value(owner)?,
        )
        .header(
            HEADER_PUBLIC_KEY,
            canonical_request_public_key_header_value(ALICE_KEYPAIR.public_key())?,
        )
        .header(
            HEADER_SIGNATURE,
            canonical_request_signature_header_value(&signature)?,
        )
        .header(
            HEADER_TIMESTAMP_MS,
            canonical_request_timestamp_header_value(timestamp_ms)?,
        )
        .header(HEADER_NONCE, nonce)
        .body(body))
}

#[test]
fn signed_ingest_posts_bind_one_public_key_and_the_exact_body() -> Result<()> {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use iroha_crypto::{Hash, HashOf, Signature};
    use iroha_test_samples::{ALICE_ID, ALICE_KEYPAIR};
    use iroha_torii::{
        HEADER_ACCOUNT, HEADER_NONCE, HEADER_PUBLIC_KEY, HEADER_SIGNATURE, HEADER_TIMESTAMP_MS,
        HEADER_WITNESS, Method, canonical_network_request_signature_message,
        canonical_public_key_header_value,
    };

    let network_id = iroha_data_model::NetworkId::from_genesis_hash(
        HashOf::from_untyped_unchecked(Hash::new(b"da-auth-regression")),
    );
    let url = reqwest::Url::parse("http://127.0.0.1/v1/da/ingest")?;
    let http = reqwest::Client::new();
    for nonce in [
        "da-replication-policy-prepare-0",
        "da-replication-policy-finalize-1",
        "taikai-da-ingest-0",
    ] {
        let body = norito::json::to_vec(nonce)?;
        let request = signed_ingest_post(&http, &url, &network_id, &ALICE_ID, body.clone(), nonce)?
            .build()?;
        let headers = request.headers();
        for name in [
            HEADER_ACCOUNT,
            HEADER_NONCE,
            HEADER_PUBLIC_KEY,
            HEADER_SIGNATURE,
            HEADER_TIMESTAMP_MS,
        ] {
            assert_eq!(headers.get_all(name).iter().count(), 1, "{name}");
        }
        assert!(!headers.contains_key(HEADER_WITNESS));
        assert_eq!(
            headers[HEADER_ACCOUNT].to_str()?,
            ALICE_ID.to_canonical_hex()?
        );
        assert_eq!(headers[HEADER_NONCE], nonce);
        assert_eq!(
            headers[HEADER_PUBLIC_KEY].to_str()?,
            canonical_public_key_header_value(ALICE_KEYPAIR.public_key())?
        );
        assert_eq!(
            request.body().and_then(reqwest::Body::as_bytes),
            Some(body.as_slice())
        );
        let message = canonical_network_request_signature_message(
            &network_id,
            &Method::POST,
            &request.url().path().parse()?,
            &body,
            headers[HEADER_TIMESTAMP_MS].to_str()?.parse()?,
            nonce,
        )?;
        let signature =
            Signature::from_bytes(&STANDARD.decode(headers[HEADER_SIGNATURE].as_bytes())?);
        signature.verify(ALICE_KEYPAIR.public_key(), &message)?;
    }
    Ok(())
}
