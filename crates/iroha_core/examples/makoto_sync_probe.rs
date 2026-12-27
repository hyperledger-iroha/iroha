//! Ask one peer a single Sumeragi `SyncRequest` with a validator seat's identity and record
//! its answer, so that the Makoto node's answer can be compared with a stock validator's.
//!
//! Build with `cargo build -p iroha_core --example makoto_sync_probe`.
//!
//!     makoto_sync_probe OBSERVER.toml SEAT.toml GENESIS REMOTE_BLS_KEY FROM_HEIGHT right|wrong OUT
//!
//! The capabilities are the stock release's (host profiles, consensus fields) derived from the
//! observer configuration, with the seat configuration's confidential flags; the identity,
//! listener and network settings are the seat's (a validator that is stopped meanwhile). The
//! remote peer is found in the seat's `trusted_peers`. `wrong` sends the request with another
//! instance inside the message. The answer is the exact `SyncResponse` bytes from the remote,
//! written to OUT; the probe prints `answer blocks=N bytes=M`, or `silent` when nothing came
//! within 8 s.
#[expect(
    dead_code,
    reason = "the probe uses only the shared transport's endpoint; its record framing, request check and bridge serve makoto_peer_transport and makoto_peer_loopback"
)]
#[path = "makoto_peer/transport.rs"]
mod transport;

#[path = "makoto_peer/bootstrap.rs"]
mod bootstrap;
use bootstrap::{load, prepare, read_genesis};
use iroha_crypto::PublicKey;
use iroha_data_model::NetworkId;
use iroha_p2p::{ConfidentialHandshakeCaps, P2pIdentityKeys};
use iroha_sumeragi::message::{SyncRequest, TrafficClass, WireMessage};
use std::{path::Path, time::Duration};
use transport::{Endpoint, Result};

#[tokio::main(flavor = "multi_thread", worker_threads = 2)]
async fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let [observer, seat, genesis, remote, from_height, which, out]: [String; 7] =
        args.try_into().map_err(|_| {
            "usage: makoto_sync_probe OBSERVER.toml SEAT.toml GENESIS REMOTE_BLS_KEY FROM_HEIGHT right|wrong OUT"
        })?;
    let observer = load(Path::new(&observer))?;
    let seat = load(Path::new(&seat))?;
    if observer.genesis.expected_hash != seat.genesis.expected_hash {
        return Err("observer and seat must use the same genesis".into());
    }
    let genesis = read_genesis(Path::new(&genesis), &observer.genesis)?;
    let remote: PublicKey = remote.parse()?;
    // Any trusted peer of the observer yields the release capabilities and the instance.
    let anchor = observer
        .common
        .trusted_peers
        .value()
        .others
        .iter()
        .next()
        .ok_or("observer has no trusted peer")?
        .id()
        .public_key()
        .clone();
    let (_, instance, mut caps) = prepare(&observer, &genesis, anchor)?;
    let features = caps.confidential.as_ref().and_then(|c| c.features);
    caps.confidential = Some(ConfidentialHandshakeCaps {
        enabled: seat.confidential.enabled,
        assume_valid: seat.confidential.assume_valid,
        verifier_backend: seat.confidential.verifier_backend.clone(),
        features,
    });
    let source = seat
        .common
        .trusted_peers
        .value()
        .others
        .iter()
        .find(|peer| peer.id().public_key() == &remote)
        .ok_or("remote is absent from the seat's trusted_peers")?
        .clone();
    let network_id = NetworkId::from_genesis_hash(seat.genesis.expected_hash);
    let keys = P2pIdentityKeys::new(seat.common.key_pair, seat.common.soranet_transport_key_pair)?;
    let endpoint =
        Endpoint::connect(keys, seat.network, network_id, caps, source, instance, None).await?;
    let mut replies = endpoint.subscribe(TrafficClass::Bulk)?;
    endpoint.wait_online().await?;
    let mut inner = instance;
    if which == "wrong" {
        inner.0[0] ^= 1;
    } else if which != "right" {
        return Err("expected right or wrong".into());
    }
    let request = WireMessage::SyncRequest(SyncRequest {
        instance: inner,
        from_height: from_height.parse()?,
        max_count: 1,
        max_bytes: 65_535,
    });
    endpoint
        .send(request.encode()?, TrafficClass::Control)
        .await?;
    let answer = tokio::time::timeout(
        Duration::from_secs(8),
        endpoint.receive(&mut replies, |m| matches!(m, WireMessage::SyncResponse(_))),
    )
    .await;
    match answer {
        Ok(Ok(bytes)) => {
            let WireMessage::SyncResponse(response) =
                WireMessage::decode(&bytes, endpoint.bulk_limit)?
            else {
                return Err("expected a SyncResponse".into());
            };
            std::fs::write(&out, &bytes)?;
            println!(
                "answer blocks={} bytes={}",
                response.blocks.len(),
                bytes.len()
            );
        }
        Ok(Err(error)) => return Err(error),
        Err(_) => {
            std::fs::write(&out, b"")?;
            println!("silent");
        }
    }
    Ok(())
}
