//! Observer bootstrap for the trusted local history capture.
use iroha_data_model::{
    block::{consensus::SumeragiRootScope, decode_framed_signed_block},
    sumeragi_finality::{
        FinalityValidator, ScheduledSlot, SumeragiFinalityProof, SumeragiFinalityVerifier,
        authenticated_genesis, core_epoch,
    },
};
use norito::json::Value;

/// Reconstruct every observer field from the captured genesis. The test chain
/// supplies the trusted signed genesis and its executed result. Consumers
/// must still verify the next block's parent and result before advancing.
pub(super) fn checkpoint(
    frame: &[u8],
    chain: &str,
    pin: &str,
) -> Result<Value, Box<dyn std::error::Error>> {
    let stored = decode_framed_signed_block(frame)?;
    let genesis = stored.canonical_resultless_proposal()?;
    if genesis.hash().to_string() != pin {
        return Err("observer genesis differs from the history pin".into());
    }
    let (epoch, scope) = authenticated_genesis(&genesis)?.into_parts();
    if scope != SumeragiRootScope::Global {
        return Err("expected Global genesis".into());
    }
    let committee: Vec<_> = epoch
        .committee
        .iter()
        .map(|member| FinalityValidator {
            public_key: member.validator.public_key().clone(),
            proof_of_possession: member.proof_of_possession.clone(),
        })
        .collect();
    let mut verifier = SumeragiFinalityVerifier::new(&genesis, chain, committee.clone())?;
    let first = verifier.verify(&SumeragiFinalityProof {
        block_header: stored.header(),
        block_wire: frame.to_vec(),
        committee,
    })?;
    if first.height() != 1 || first.core_hash().as_bytes() != genesis.hash().as_ref() {
        return Err("expected executed genesis at height one".into());
    }
    let ScheduledSlot::Ready(next) = &first.commitment().schedule.next else {
        return Err("captured genesis authorizes no successor".into());
    };
    if next.height != 2 || next.epoch != epoch {
        return Err("first observer slot is outside the genesis committee".into());
    }
    let id = core_epoch(&epoch)?.id;
    let layout = epoch.da_layout;
    let mut roster = Vec::new();
    for member in &epoch.committee {
        let (_, key) = member.validator.public_key().try_to_bytes()?;
        roster.push(norito::json!({
            "key": (hex::encode(key)),
            "pop": (hex::encode(&member.proof_of_possession))
        }));
    }
    Ok(norito::json!({
        "height": 1, "block_hash": pin, "execution_result": (hex::encode(first.result().as_bytes())),
        "genesis_hash": pin, "chain_id_hex": (hex::encode(chain.as_bytes())),
        "instance": (hex::encode(verifier.instance().as_bytes())), "wire_profile": 2,
        "epochs": [{
            "epoch": (id.epoch), "context": (hex::encode(id.context.as_bytes())),
            "first": (next.height), "last": (epoch.authorization.last_height),
            "layout": {
                "chunk_size": (layout.chunk_size_bytes), "data_shards": (layout.data_shards),
                "parity_shards": (layout.parity_shards), "max_payload": (layout.max_payload_size_bytes),
                "max_chunks": (layout.max_chunk_count)
            },
            "roster": roster
        }]
    }))
}

#[test]
fn observer_fields_follow_the_pinned_genesis_and_reject_another_pin() {
    iroha_data_model::isi::set_instruction_registry(
        iroha_data_model::instruction_registry::default(),
    );
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/core/first_release_history");
    let manifest: Value = norito::json::from_slice(
        &std::fs::read(dir.join("manifest.json")).expect("fixture manifest"),
    )
    .expect("history metadata");
    let frame = std::fs::read(dir.join("block-1.wire")).expect("stored genesis");
    let chain = manifest["chain_id"].as_str().expect("chain label");
    let pin = manifest["blocks"][0]["block_hash"]
        .as_str()
        .expect("genesis hash");
    let actual = checkpoint(&frame, chain, pin).expect("genesis checkpoint");
    assert_eq!(actual, manifest["observer_checkpoint"]);
    assert_eq!(actual["epochs"][0]["first"].as_u64(), Some(2));
    assert_eq!(
        actual["epochs"][0]["roster"].as_array().unwrap().len() as u64,
        manifest["validators"]
            .as_u64()
            .expect("number of validators")
    );
    assert!(checkpoint(&frame, chain, &"00".repeat(32)).is_err());
    assert!(checkpoint(&frame[..frame.len() - 1], chain, pin).is_err());
}
