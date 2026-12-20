//! Local APNs wire checks and signed device enrollment shared by the process tests.
//! Each owner chooses when to respond and how to verify the ledger.
use eyre::{Result, ensure, eyre};
use iroha_crypto::{HashOf, KeyPair};
use iroha_data_model::{
    account::AccountId, block::BlockHeader, transaction::TransactionEntrypoint,
};
use iroha_test_network::{NetworkBuilder, NetworkPeer};
use norito::json::Value;
use std::{
    io::Read as _,
    net::TcpListener,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use tokio::{io::AsyncReadExt as _, runtime::Runtime};

const TOPIC: &str = "tech.iroha.wallet";
const TOKEN: &str = "abababababababababababababababababababababababababababababababab";

pub(crate) fn configure(recipe: NetworkBuilder) -> Result<(NetworkBuilder, TcpListener)> {
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let endpoint = format!("http://{}", listener.local_addr()?);
    let key = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../crates/iroha_torii/src/push/jwt/fixtures/ec-p256-pkcs8.pem")
        .canonicalize()?;
    let key = key
        .to_str()
        .ok_or_else(|| eyre!("non-UTF-8 test fixture path"))?;
    Ok((
        recipe.with_config_layer(|layer| {
            layer.write(["torii", "push", "enabled"], true);
            layer.write(["torii", "push", "apns_topic"], TOPIC);
            layer.write(["torii", "push", "apns_team_id"], "team-id");
            layer.write(["torii", "push", "apns_key_id"], "key-id");
            layer.write(["torii", "push", "apns_private_key_path"], key);
            layer.write(["torii", "push", "apns_endpoint"], endpoint);
        }),
        listener,
    ))
}

pub(crate) const SUCCESS: &[u8] =
    b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";

/// Parse one bounded request without retaining provider headers.
pub(crate) async fn read_body(stream: &mut tokio::net::TcpStream) -> Result<Value> {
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

pub(crate) fn read_record(path: &Path, limit: u64) -> Result<Value> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)?
        .take(limit + 1)
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= limit);
    Ok(norito::json::from_slice(&bytes)?)
}

pub(crate) fn register(
    peer: &NetworkPeer,
    rt: &Runtime,
    parent: &BlockHeader,
    deadline: Instant,
    account: &AccountId,
    key: &KeyPair,
) -> Result<PathBuf> {
    use iroha::client::{
        canonical_network_request_signature_message, canonical_request_account_header_value,
        canonical_request_public_key_header_value, canonical_request_signature_header_value,
    };
    use iroha_torii::{
        HEADER_ACCOUNT, HEADER_NONCE, HEADER_PUBLIC_KEY, HEADER_SIGNATURE, HEADER_TIMESTAMP_MS,
    };
    let root = peer.kura_store_dir().join("torii/push");
    // Initialization publishes the whole push directory by rename. Only
    // its initial absence can be transient. A missing cursor in a published
    // directory is a hard error, including on every subsequent reopen.
    while !root.try_exists()? {
        ensure!(
            Instant::now() < deadline,
            "voter did not initialize its push store"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    if parent.height().get() == 1 {
        // H1 has no independent native certificate. At a genesis-only tip,
        // Torii must retain its origin until H2 authenticates that first block.
        ensure!(
            read_record(&root.join("applied-block-cursor.json"), 1024)?
                == norito::json!({"version": 1, "height": 0, "block_hash": null}),
            "genesis-only observer must start at the unpublished origin"
        );
    } else {
        wait_cursor(&root, parent, deadline)?;
    }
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
    let nonce = format!("paid-restart-{}", now.as_nanos());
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
    let response =
        rt.block_on(async { tokio::time::timeout_at(deadline.into(), req.send()).await })??;
    ensure!(
        response.status() == reqwest::StatusCode::ACCEPTED,
        "device registration returned {}",
        response.status()
    );
    Ok(root)
}

pub(crate) fn cursor(block: &BlockHeader) -> Value {
    norito::json!({
        "version": 1,
        "height": (block.height().get()),
        "block_hash": (block.hash())
    })
}

pub(crate) fn wait_cursor(root: &Path, block: &BlockHeader, deadline: Instant) -> Result<()> {
    let expected = cursor(block);
    loop {
        let cursor = read_record(&root.join("applied-block-cursor.json"), 1024)?;
        if cursor == expected {
            return Ok(());
        }
        ensure!(
            Instant::now() < deadline
                && cursor
                    .get("height")
                    .and_then(Value::as_u64)
                    .is_some_and(|h| h < block.height().get()),
            "wrong durable cursor for certified H{}",
            block.height().get()
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}

pub(crate) fn incoming(
    account: &AccountId,
    entrypoint: HashOf<TransactionEntrypoint>,
    height: u64,
) -> Value {
    norito::json!({
        "aps": {"content-available": 1},
        "iroha": {
            "account_id": (account.to_string()),
            "activity_kind": "Transfer",
            "direction": "incoming",
            "tx_hash": (entrypoint.to_string()),
            "block_height": (height.to_string()),
            "instruction_index": "0"
        }
    })
}

pub(crate) fn wait_empty(root: &Path, deadline: Instant) -> Result<()> {
    while std::fs::read_dir(root.join("queue"))?
        .next()
        .transpose()?
        .is_some()
    {
        ensure!(
            Instant::now() < deadline,
            "acknowledged push job did not drain"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    Ok(())
}
