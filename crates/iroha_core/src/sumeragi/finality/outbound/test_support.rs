//! Outbound certificates of test chains, for readers outside this crate.

use std::{collections::BTreeMap, path::Path, sync::Arc};

use iroha_crypto::{KeyPair, PublicKey};

use super::{
    OutboundBlockV1, OutboundErrorV1, OutboundHeightV1, OutboundSignerV1, OutboundStoreV1, Result,
    SettledV1, enroll, read_final,
};
use crate::sumeragi::test_chain::CertifiedTestChain;

/// Certify the final blocks of `chain` after genesis and let its readers serve the certificates.
///
/// `seats` are the validators with their outbound BLS keys; at least a quorum is needed. Each
/// signs in a directory of its own below `folder`. The chain keeps the first store it gets.
///
/// # Errors
/// Whatever the signer, the aggregation or the store refuses, and more than one batch of blocks.
pub fn certify(
    chain: &CertifiedTestChain,
    seats: &[(PublicKey, KeyPair)],
    folder: &Path,
) -> Result<()> {
    let network = chain.network_id();
    let view = chain.state().view();
    let heights = read_final(&view, 2, chain.height(), &|| true)?;
    let blocks: Vec<&OutboundBlockV1> = heights
        .iter()
        .filter_map(|height| match height {
            OutboundHeightV1::Final(block) => Some(&**block),
            OutboundHeightV1::Exempt(_) => None,
        })
        .collect();
    let mut shares = vec![BTreeMap::new(); blocks.len()];
    for (index, (validator, key)) in seats.iter().enumerate() {
        let folder = folder.join(index.to_string());
        enroll(&folder, validator, key)?;
        let signer = OutboundSignerV1::open(&folder, network, validator)?;
        for (share, shares) in signer
            .sign(&|_| Ok(false), &blocks)?
            .into_iter()
            .zip(&mut shares)
        {
            shares.insert(share.position, share.signature);
        }
    }
    let settled = blocks
        .iter()
        .zip(&shares)
        .map(|(block, shares)| {
            block
                .aggregate(shares)?
                .map(SettledV1::Certified)
                .ok_or(OutboundErrorV1::Source("too few seats"))
        })
        .collect::<Result<Vec<_>>>()?;
    let store = Arc::new(OutboundStoreV1::open(&folder.join("served"), network)?);
    store.settle(&settled)?;
    chain.kura().attach_outbound_certificates(store);
    Ok(())
}
