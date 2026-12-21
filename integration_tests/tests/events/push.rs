//! Signed device reassignment during a live APNs request on four local validators.
//! The ordinary node API and the repository's test signing key suffice.
use eyre::{Result, ensure, eyre};
use integration_tests::sandbox;
use iroha::data_model::{
    prelude::{AccountId, AssetDefinitionId, AssetId, SignedTransaction, Transfer},
    transaction::FeePaymentIntent,
};
use iroha_crypto::KeyPair;
use iroha_model_base::domain::DomainId;
use iroha_test_network::{Network, NetworkBuilder, NetworkPeer};
use iroha_test_samples::{ALICE_ID, ALICE_KEYPAIR, BOB_ID, BOB_KEYPAIR};
use norito::json::Value;
use std::{fs, io::Read as _, path::Path, time::Duration};
use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _},
    net::TcpListener,
    time::{interval, timeout},
};

const TOPIC: &str = "tech.iroha.wallet";
const TOKEN: &str = "abababababababababababababababababababababababababababababababab";

const SUCCESS: &[u8] = b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";

/// Parse one bounded request without retaining provider headers.
async fn read_body(stream: &mut tokio::net::TcpStream) -> Result<Value> {
    let mut request = [0_u8; 8192];
    let mut n = 0;
    let end = loop {
        let read = stream.read(&mut request[n..]).await?;
        ensure!(read != 0, "missing or oversized local push request");
        n += read;
        if let Some(offset) = request[..n].windows(4).position(|s| s == b"\r\n\r\n") {
            break offset + 4;
        }
    };
    let headers = std::str::from_utf8(&request[..end])?;
    ensure!(headers.lines().next() == Some(format!("POST /3/device/{TOKEN} HTTP/1.1").as_str()));
    let header = |key: &str| {
        headers
            .lines()
            .filter_map(|line| line.split_once(':'))
            .find(|(name, _)| name.eq_ignore_ascii_case(key))
            .map(|(_, value)| value.trim())
    };
    ensure!(header("apns-topic") == Some(TOPIC) && header("apns-push-type") == Some("background"));
    ensure!(header("authorization").is_some_and(|v| v.starts_with("Bearer ")));
    let size = header("content-length")
        .ok_or_else(|| eyre!("missing push size"))?
        .parse::<usize>()?;
    ensure!(size <= request.len() - end && n <= end + size);
    stream.read_exact(&mut request[n..end + size]).await?;
    Ok(norito::json::from_slice(&request[end..end + size])?)
}

fn read_record(path: &Path, limit: u64) -> Result<Value> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)?
        .take(limit + 1)
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= limit);
    Ok(norito::json::from_slice(&bytes)?)
}

async fn register(peer: &NetworkPeer, account: &AccountId, key: &KeyPair) -> Result<()> {
    use iroha::client::{
        canonical_network_request_signature_message, canonical_request_account_header_value,
        canonical_request_public_key_header_value, canonical_request_signature_header_value,
    };
    use iroha_torii::{
        HEADER_ACCOUNT, HEADER_NONCE, HEADER_PUBLIC_KEY, HEADER_SIGNATURE, HEADER_TIMESTAMP_MS,
    };
    let url = reqwest::Url::parse(&peer.torii_url())?.join("/v1/notify/devices")?;
    ensure!(url.host_str() == Some("127.0.0.1"));
    let body = norito::json::to_vec(&norito::json!({
        "account_id": (account.to_string()),
        "platform": "APNS",
        "token": TOKEN,
        "topics": []
    }))?;
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?;
    let millis = u64::try_from(now.as_millis())?;
    let nonce = format!("push-reassign-{}", now.as_nanos());
    let message = canonical_network_request_signature_message(
        peer.client().client().network_id(),
        &iroha::http::Method::POST,
        &url,
        &body,
        millis,
        &nonce,
    )?;
    let signature = iroha_crypto::Signature::try_new(key.private_key(), &message)?;
    let req = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .build()?
        .post(url)
        .header("Content-Type", "application/json")
        .header(
            HEADER_ACCOUNT,
            canonical_request_account_header_value(account)?,
        )
        .header(
            HEADER_PUBLIC_KEY,
            canonical_request_public_key_header_value(key.public_key())?,
        )
        .header(
            HEADER_SIGNATURE,
            canonical_request_signature_header_value(&signature)?,
        )
        .header(HEADER_TIMESTAMP_MS, millis.to_string())
        .header(HEADER_NONCE, nonce)
        .body(body);

    let response = req.timeout(Duration::from_secs(10)).send().await?;
    ensure!(
        response.status() == reqwest::StatusCode::ACCEPTED,
        "device registration returned {}",
        response.status()
    );
    Ok(())
}

fn one_record(dir: &Path) -> Result<Value> {
    let mut entries = fs::read_dir(dir)?;
    let entry = entries
        .next()
        .transpose()?
        .ok_or_else(|| eyre!("missing push record"))?;
    ensure!(
        entry.file_type()?.is_file() && entries.next().is_none(),
        "expected one push record"
    );
    read_record(&entry.path(), 16 * 1024)
}

async fn wait_for_drain(root: &Path, height: u64) -> Result<()> {
    timeout(Duration::from_secs(30), async {
        let mut poll = interval(Duration::from_millis(50));
        loop {
            poll.tick().await;
            let cursor = read_record(&root.join("applied-block-cursor.json"), 1024)?;
            let current = cursor
                .get("height")
                .and_then(Value::as_u64)
                .ok_or_else(|| eyre!("missing push cursor"))?;
            ensure!(
                current <= height,
                "push advanced past the expected transfer"
            );
            // The queue directory is created by the first job, after H2.
            if current == height
                && (height == 2
                    || fs::read_dir(root.join("queue"))?
                        .next()
                        .transpose()?
                        .is_none())
            {
                return Ok(());
            }
        }
    })
    .await
    .map_err(|_| eyre!("push did not finish H{height}"))?
}

// The ten-second registration call must complete inside the provider's
// thirty-second request timeout. No chain query runs on this critical path.
async fn serve_transfer(
    listener: &TcpListener,
    network: &Network,
    height: u64,
    tx: &SignedTransaction,
) -> Result<()> {
    let owner = &network.validators()[2];
    let root = owner.kura_store_dir().join("torii/push");
    let (mut stream, remote) = timeout(network.sync_timeout(), listener.accept()).await??;
    ensure!(remote.ip().is_loopback());
    timeout(Duration::from_secs(20), async {
        let body = read_body(&mut stream).await?;
        let (recipient, direction) = if height == 3 {
            (&*ALICE_ID, "outgoing")
        } else {
            (&*BOB_ID, "incoming")
        };
        let expected = norito::json!({
            "aps": {"content-available": 1},
            "iroha": {
                "account_id": (recipient.to_string()), "activity_kind": "Transfer",
                "direction": (direction), "tx_hash": (tx.hash_as_entrypoint().to_string()),
                "block_height": (height.to_string()), "instruction_index": "0"
            }
        });
        ensure!(body == expected, "unexpected push for H{height}");
        let job = one_record(&root.join("queue"))?;
        ensure!(job.get("attempts").and_then(Value::as_u64) == Some(0));
        if height == 3 {
            // The original request has reached the provider. Enroll Bob
            // with that same token before releasing Alice's rejection.
            register(owner, &BOB_ID, &BOB_KEYPAIR).await?;
            ensure!(one_record(&root.join("queue"))? == job);
        }
        // H4 acknowledges Bob's first transfer after restart. H5 is a
        // control that must actually remove the current registration.
        if height == 4 {
            stream.write_all(SUCCESS).await?;
        } else {
            let timestamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_millis();
            let rejection = format!(r#"{{"reason":"Unregistered","timestamp":{timestamp}}}"#);
            let response = format!("HTTP/1.1 410 Gone\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{rejection}",rejection.len());
            stream.write_all(response.as_bytes()).await?;
        }
        Ok::<_, eyre::Report>(())
    })
    .await?
}

async fn exercise(network: &Network, listener: &TcpListener) -> Result<()> {
    ensure!(network.validators().len() == 4);
    let owner = &network.validators()[2];
    let root = owner.kura_store_dir().join("torii/push");
    let client = network.validators()[0].client();
    let account = client.account_client();
    let rose = AssetId::new(
        AssetDefinitionId::derive_from_components(
            DomainId::try_new("wonderland", "universal")?,
            "rose".parse()?,
        ),
        ALICE_ID.clone(),
    );

    // H2 authenticates the genesis prefix before enrollment. The four
    // transfers spend ten of Alice's thirteen genesis units in total.
    for amount in 1..=4_u32 {
        let height = u64::from(amount) + 1;
        let tx = super::quoted_transaction(
            &client,
            iroha::client::AccountTransactionDraft::new(
                [Transfer::asset_quantity(
                    rose.clone(),
                    amount,
                    BOB_ID.clone(),
                )],
                FeePaymentIntent::authority(Vec::new(), None),
                <_>::default(),
            ),
        )
        .await?;
        let submit = async {
            account.submit_transaction_and_wait(&tx).await?;
            Ok::<_, eyre::Report>(())
        };
        if height == 2 {
            submit.await?;
            network.ensure_blocks(height).await?;
            wait_for_drain(&root, height).await?;
            register(owner, &ALICE_ID, &ALICE_KEYPAIR).await?;
            continue;
        }

        let provider = serve_transfer(listener, network, height, &tx);
        tokio::try_join!(submit, provider)?;
        network.ensure_blocks(height).await?;
        wait_for_drain(&root, height).await?;
        let devices = root.join("devices");
        if height == 5 {
            ensure!(
                fs::read_dir(devices)?.next().transpose()?.is_none(),
                "current rejection did not retire Bob's token"
            );
            continue;
        }
        let record = one_record(&devices)?;
        ensure!(
            record.get("account_id").and_then(Value::as_str) == Some(BOB_ID.to_string().as_str())
        );
        if height == 3 {
            let pid = owner
                .process_id()
                .await
                .ok_or_else(|| eyre!("missing notification owner"))?;
            ensure!(owner.shutdown_if_started().await);
            ensure!(one_record(&devices)? == record);
            let layers = network.config_layers_for_peer(owner).collect::<Vec<_>>();
            timeout(
                network.peer_startup_timeout(),
                owner.start_checked(layers.iter(), None),
            )
            .await??;
            ensure!(
                owner.process_id().await.is_some_and(|new| new != pid),
                "notification owner did not restart"
            );
            network.ensure_blocks(height).await?;
            ensure!(one_record(&devices)? == record);
        }
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn late_apns_rejection_survives_reassignment_and_restart() -> Result<()> {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let endpoint = format!("http://{}", listener.local_addr()?);
    let key = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../crates/iroha_torii/src/push/jwt/fixtures/ec-p256-pkcs8.pem")
        .canonicalize()?;
    let key = key
        .to_str()
        .ok_or_else(|| eyre!("non-UTF-8 fixture path"))?;
    let builder = NetworkBuilder::new()
        .with_peers(4)
        .with_config_layer(|layer| {
            layer.write(["torii", "push", "enabled"], true);
            layer.write(["torii", "push", "apns_topic"], TOPIC);
            layer.write(["torii", "push", "apns_team_id"], "team-id");
            layer.write(["torii", "push", "apns_key_id"], "key-id");
            layer.write(["torii", "push", "apns_private_key_path"], key);
            layer.write(["torii", "push", "apns_endpoint"], endpoint);
            layer.write(["torii", "push", "request_timeout_ms"], 30_000_i64);
        });
    let Some(network) = sandbox::start_network_async_or_skip(
        builder,
        stringify!(late_apns_rejection_survives_reassignment_and_restart),
    )
    .await?
    else {
        return Ok(());
    };
    let result = exercise(&network, &listener).await;
    network.shutdown_and_release().await;
    result
}
