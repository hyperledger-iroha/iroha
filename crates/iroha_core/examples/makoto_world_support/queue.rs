//! Reassemble the Makoto leader's application from the fixture payer's original transaction.
use super::*;
use iroha_core::tx::AcceptedTransaction;
use iroha_data_model::{
    block::decode_framed_signed_block, crypto_admission_policy::CryptoAdmissionPolicyV1,
};
use iroha_primitives::time::TimeSource;
use std::time::{SystemTime, UNIX_EPOCH};

pub(super) fn issue(
    out: &Path,
    chain: &CertifiedTestChain,
    key: &KeyPair,
    asset: &AssetDefinitionId,
) -> Result<()> {
    let payment = FeePaymentIntent::authority(
        vec![FeeChargeLimit {
            kind: FeeChargeKind::Nexus,
            asset_definition_id: asset.clone(),
            max_amount: 10_000_u32.into(),
        }],
        None,
    );
    let mut tx = TransactionBuilder::new(
        chain.network_id(),
        AccountId::new(key.public_key().clone()),
        payment,
    )
    .with_instructions([Log::new(Level::INFO, "native queue input".to_owned())]);
    tx.set_creation_time(SystemTime::now().duration_since(UNIX_EPOCH)?);
    tx.set_ttl(Duration::from_secs(60));
    let original = tx.try_sign(key.private_key())?;
    fs::write(out.join("input.nrt"), norito::encode_canonical(&original)?)?;
    Ok(())
}

pub(super) fn check(out: &Path, chain: &mut CertifiedTestChain) -> Result<()> {
    let original = fs::read(out.join("block.nrt"))?;
    let produced = decode_framed_signed_block(&original)?;
    let input: SignedTransaction = norito::decode_canonical(&fs::read(out.join("input.nrt"))?)?;
    let timestamp = produced.header().creation_time();
    let (_, clock) = TimeSource::new_mock(timestamp);
    let rebuilt = {
        let world = chain.state().world_view();
        let cadence =
            Duration::from_millis(world.consensus_schedule().ready(2)?.params.block_time_ms);
        let accepted = AcceptedTransaction::accept_with_time_source(
            input,
            &chain.network_id(),
            Duration::from_secs(1),
            world.parameters().transaction(),
            &CryptoAdmissionPolicyV1::new(vec![Algorithm::Ed25519])?,
            &clock,
        )?;
        payload::assemble(
            chain.state(),
            payload::Assembly {
                parent: chain.genesis(),
                view: 0,
                cadence,
                proposed_time: timestamp,
            },
            &[accepted],
        )?
    };
    assert_eq!(payload::encode(&rebuilt)?, original);
    let source = chain.author_proposal(rebuilt, Default::default());
    let (round, signers) = super::fresh_proposal(chain, &source, &out.join("proposal"))?;
    let mut pending = chain.begin_available_proposal(round)?;
    let result = pending.result();
    assert_eq!(
        fs::read(out.join("result.bin"))?.as_slice(),
        result.0.as_slice()
    );
    let committed = pending.publish(signers)?;
    fs::write(out.join("certified.wire"), committed.block().encode_wire()?)?;
    drop(pending);
    fs::write(out.join("world.nrt"), super::scan_applied(chain.state())?)?;
    Ok(())
}
