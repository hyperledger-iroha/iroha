//! Serve a selected set of genuine Kura rows across an authenticated loopback P2P session.
//! Only the disposable integration harness runs this source. Closing stdin ends the service.
#[path = "makoto_peer/bootstrap.rs"]
mod bootstrap;
#[path = "makoto_peer/original_rows.rs"]
mod original_rows;
#[expect(
    dead_code,
    reason = "the row source uses only the shared transport's endpoint; its record framing, request check and bridge serve makoto_peer_transport and makoto_peer_loopback"
)]
#[path = "makoto_peer/transport.rs"]
mod transport;

use iroha_core::kura::{CanonicalKuraEvidenceLimits, CanonicalKuraEvidenceReader};
use iroha_data_model::{NetworkId, block::decode_framed_signed_block};
use iroha_p2p::P2pIdentityKeys;
use iroha_sumeragi::{
    availability::RowBytes,
    message::{PayloadChunk, SyncResponse, TrafficClass, WireMessage},
    types::Hash32,
};
use std::{collections::BTreeSet, io::Read as _, path::Path};
use transport::{Endpoint, Result};

async fn serve(
    endpoint: Endpoint,
    block: original_rows::Block,
    instance: Hash32,
    indices: BTreeSet<u32>,
    queued: Option<PayloadChunk>,
) -> Result<()> {
    let mut control = endpoint.subscribe(TrafficClass::Control)?;
    println!("ready");
    endpoint.wait_online().await?;
    loop {
        let frame = endpoint
            .receive(&mut control, |m| {
                matches!(
                    m,
                    WireMessage::SyncRequest(_) | WireMessage::PayloadRequest(_)
                )
            })
            .await?;
        match WireMessage::decode(&frame, 65535)? {
            WireMessage::SyncRequest(r)
                if r.instance == instance && r.from_height == block.entry.commit_qc.height =>
            {
                let original = WireMessage::SyncResponse(SyncResponse {
                    instance,
                    blocks: vec![block.entry.clone()],
                });
                endpoint
                    .send(original.encode()?, original.traffic_class())
                    .await?;
            }
            WireMessage::PayloadRequest(r)
                if r.instance == instance
                    && r.height == block.entry.commit_qc.height
                    && r.block_hash == block.entry.commit_qc.block_hash =>
            {
                let original = WireMessage::PayloadManifest(block.entry.manifest.clone());
                endpoint
                    .send(original.encode()?, original.traffic_class())
                    .await?;
                if let Some(row) = &queued {
                    // Model an already queued row arriving on the authenticated connection.
                    let frame = WireMessage::PayloadChunk(row.clone());
                    endpoint
                        .send(frame.encode()?, frame.traffic_class())
                        .await?;
                }
                for row in &block.rows {
                    if indices.contains(&row.index) {
                        let original = WireMessage::PayloadChunk(row.clone());
                        endpoint
                            .send(original.encode()?, original.traffic_class())
                            .await?;
                    }
                }
            }
            _ => return Err("request does not name the archived source".into()),
        }
    }
}

fn load_block(kura: &Path, height: u64) -> Result<original_rows::Block> {
    let mut store = CanonicalKuraEvidenceReader::open(
        kura,
        CanonicalKuraEvidenceLimits {
            first_height: height,
            last_height: height,
            max_committed_blocks: 1_000_000,
            max_store_data_bytes: 2 * 1024 * 1024 * 1024,
            max_carrier_bytes: 32 * 1024 * 1024,
            max_output_bytes: 32 * 1024 * 1024,
            max_decode_allocation_bytes: 512 * 1024 * 1024,
            #[cfg(unix)]
            owner_uid: std::os::unix::fs::MetadataExt::uid(&std::fs::metadata(&kura)?),
        },
    )?;
    let wire = store.read_carrier(height)?;
    let block = original_rows::captured(&decode_framed_signed_block(&wire)?)?;
    store.finish()?.recheck_sources()?;
    Ok(block)
}
fn queued_row(
    block: &original_rows::Block,
    other: original_rows::Block,
    mode: &str,
) -> Result<PayloadChunk> {
    if block.entry.commit_qc.height == other.entry.commit_qc.height
        || block.entry.manifest.header.instance != other.entry.manifest.header.instance
    {
        return Err("queued row needs a different height in the same instance".into());
    }
    let mut row = block.rows.get(1).ok_or("missing current row one")?.clone();
    match mode {
        "original" => Ok(other
            .rows
            .into_iter()
            .nth(1)
            .ok_or("missing queued row one")?),
        "wrong-hash" => {
            row.block_hash = other.entry.commit_qc.block_hash;
            Ok(row)
        }
        "wrong-bytes" => {
            let mut bytes = row.bytes.as_slice().to_vec();
            bytes[0] ^= 1;
            row.bytes = RowBytes::from_untrusted(bytes).map_err(|_| "bad row length")?;
            Ok(row)
        }
        _ => Err("expected original, wrong-hash or wrong-bytes".into()),
    }
}

#[tokio::main(flavor = "multi_thread", worker_threads = 2)]
async fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let [seat, observer, genesis, kura, height, indices, extra @ ..] = args.as_slice() else {
        return Err(
            "usage: makoto_row_source SEAT.toml OBSERVER.toml GENESIS.wire KURA HEIGHT INDICES [--queued OTHER_HEIGHT original|wrong-hash|wrong-bytes]"
                .into(),
        );
    };
    let seat = bootstrap::load(Path::new(seat))?;
    let observer = bootstrap::load(Path::new(observer))?;
    let genesis = bootstrap::read_genesis(Path::new(genesis), &observer.genesis)?;
    let (source, instance, caps) = bootstrap::prepare(
        &observer,
        &genesis,
        seat.common.peer.id().public_key().clone(),
    )?;
    if source != seat.common.peer
        || !seat
            .common
            .trusted_peers
            .value()
            .others
            .iter()
            .any(|peer| peer == &observer.common.peer)
    {
        return Err(
            "source and observer must share the same pinned identities and addresses".into(),
        );
    }
    let height = height.parse::<u64>()?;
    let interleave = match extra {
        [] => None,
        [flag, other, mode] if flag == "--queued" => Some((other.parse::<u64>()?, mode.as_str())),
        _ => return Err("invalid queued-row arguments".into()),
    };
    let kura = Path::new(kura).canonicalize()?;
    let block = load_block(&kura, height)?;
    let queued = if let Some((other, mode)) = interleave {
        Some(queued_row(&block, load_block(&kura, other)?, mode)?)
    } else {
        None
    };
    let indices = indices
        .split(',')
        .map(str::parse)
        .collect::<std::result::Result<BTreeSet<u32>, _>>()?;
    if indices.is_empty() || indices.iter().any(|i| *i as usize >= block.rows.len()) {
        return Err("row index exceeds block".into());
    }
    let keys = P2pIdentityKeys::new(seat.common.key_pair, seat.common.soranet_transport_key_pair)?;
    let endpoint = Endpoint::connect(
        keys,
        seat.network,
        NetworkId::from_genesis_hash(genesis.0.hash()),
        caps,
        observer.common.peer,
        instance,
        None,
    )
    .await?;
    tokio::select! {
        result=serve(endpoint,block,instance,indices,queued)=>result,
        result=tokio::task::spawn_blocking(||std::io::stdin().read_to_end(&mut Vec::new()))=>{let _=result??;Ok(())},
    }
}
