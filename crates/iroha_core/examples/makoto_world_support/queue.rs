//! Reassemble the Makoto leader's application from the fixture payer's original transaction.
use super::*;
use iroha_core::tx::AcceptedTransaction;
use iroha_data_model::{
    block::decode_framed_signed_block, crypto_admission_policy::CryptoAdmissionPolicyV1,
};
use iroha_primitives::time::TimeSource;
use std::time::{SystemTime, UNIX_EPOCH};

fn count() -> Result<usize> {
    let count = env::args()
        .nth(3)
        .as_deref()
        .unwrap_or("1")
        .parse::<usize>()?;
    if !(1..=128).contains(&count) {
        return Err("expected 1..=128 signed inputs".into());
    }
    Ok(count)
}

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
    let now = SystemTime::now().duration_since(UNIX_EPOCH)?;
    for index in 0..count()? {
        let mut tx = TransactionBuilder::new(
            chain.network_id(),
            AccountId::new(key.public_key().clone()),
            payment.clone(),
        )
        .with_instructions([Log::new(Level::INFO, format!("native queue input {index}"))]);
        tx.set_creation_time(now);
        tx.set_ttl(Duration::from_secs(60));
        let signed = tx.try_sign(key.private_key())?;
        fs::write(
            out.join(format!("input-{index}.nrt")),
            norito::encode_canonical(&signed)?,
        )?;
    }
    Ok(())
}

pub(super) fn check(out: &Path, chain: &mut CertifiedTestChain) -> Result<()> {
    let refusal = env::args().nth(4).as_deref() == Some("--expect-capacity-refusal");
    let (original, timestamp) = if refusal {
        (None, SystemTime::now().duration_since(UNIX_EPOCH)?)
    } else {
        let body = fs::read(out.join("block.nrt"))?;
        let timestamp = decode_framed_signed_block(&body)?.header().creation_time();
        (Some(body), timestamp)
    };
    let inputs = (0..count()?)
        .map(|index| -> Result<SignedTransaction> {
            Ok(norito::decode_canonical(&fs::read(
                out.join(format!("input-{index}.nrt")),
            )?)?)
        })
        .collect::<Result<Vec<_>>>()?;
    let (_, clock) = TimeSource::new_mock(timestamp);
    let (rebuilt, control) = {
        let world = chain.state().world_view();
        let block = world.parameters().block();
        let capacity = block
            .fastpq_source()
            .maximum_network_inputs(block.execution_output())?;
        assert_eq!(inputs.len() > capacity as usize, refusal);
        let cadence =
            Duration::from_millis(world.consensus_schedule().ready(2)?.params.block_time_ms);
        let policy = CryptoAdmissionPolicyV1::new(vec![Algorithm::Ed25519])?;
        let accepted = inputs
            .into_iter()
            .map(|tx| {
                AcceptedTransaction::accept_with_time_source(
                    tx,
                    &chain.network_id(),
                    Duration::from_secs(1),
                    world.parameters().transaction(),
                    &policy,
                    &clock,
                )
            })
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let assemble = |inputs: &[AcceptedTransaction<'static>]| {
            payload::assemble(
                chain.state(),
                payload::Assembly {
                    parent: chain.genesis(),
                    view: 0,
                    cadence,
                    proposed_time: timestamp,
                },
                inputs,
            )
        };
        let control = if refusal {
            Some(assemble(&accepted[..capacity as usize])?)
        } else {
            None
        };
        (assemble(&accepted)?, control)
    };
    if let Some(original) = original {
        assert_eq!(payload::encode(&rebuilt)?, original);
    }
    let source = chain.author_proposal(rebuilt, Default::default());
    if let Some(control) = control {
        let reason = chain
            .begin_available_proposal(source)
            .err()
            .ok_or("stock State worker accepted a carrier above capacity")?;
        if !reason.contains("Ok(Some(Invalid))") || !reason.contains("TransactionValidationFailed")
        {
            return Err(format!("unexpected over-capacity refusal: {reason}").into());
        }
        // The public State worker projects the reason to TransactionValidationFailed.
        // Execute the very same prefix at the same parent and timestamp through that worker.
        let allowed = chain.author_proposal(control, Default::default());
        let valid = chain.begin_available_proposal(allowed)?;
        drop(valid);
        println!("Rust rejected the excess input and executed the prefix at the frozen capacity");
        return Ok(());
    }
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
