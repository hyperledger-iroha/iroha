//! Bounded complete new-service receipt proofs from exact retained ordinary writes.
use super::*;
use iroha_data_model::institutional_fee_evidence::*;

/// Open every original institutional receipt under its one mandatory snapshot.
/// A baseline archive without the new key is unavailable, never an empty corpus.
/// # Errors
/// Missing/duplicate/reserved-family mismatch, oversized, noncanonical or incomplete originals.
pub fn institutional_fee_evidence_block_proof_v1(
    witness: &ExecWitness,
) -> Result<(InstitutionalFeeEvidenceBlockProofV1, Hash), String> {
    let mut count = 0usize;
    let mut bytes = 0usize;
    let mut snapshots = 0usize;
    for entry in &witness.writes {
        match entry.key.first() {
            Some(tag) if *tag == INSTITUTIONAL_ACCOUNTING_RECORD_TAG_V1 => {
                count = count.checked_add(1).ok_or("institutional count overflow")?;
                bytes = bytes
                    .checked_add(entry.value.len())
                    .ok_or("institutional bytes overflow")?;
                if entry.key.len() != 33
                    || count > MAX_INSTITUTIONAL_ACCOUNTING_RECORDS_V1
                    || bytes > MAX_INSTITUTIONAL_ACCOUNTING_BLOCK_BYTES_V1
                {
                    return Err(
                        "institutional archived corpus exceeds exact count/key/byte bounds".into(),
                    );
                }
            }
            Some(tag) if *tag == INSTITUTIONAL_ACCOUNTING_WITNESS_KEY_V1[0] => {
                snapshots += 1;
                if entry.key != INSTITUTIONAL_ACCOUNTING_WITNESS_KEY_V1
                    || entry.value.len() > MAX_INSTITUTIONAL_ACCOUNTING_BLOCK_BYTES_V1
                {
                    return Err("institutional snapshot namespace or value bounds differ".into());
                }
            }
            _ => (),
        }
    }
    if snapshots != 1 {
        return Err(
            "institutional complete accounting snapshot is unavailable or duplicated".into(),
        );
    }
    let mut ordinary = BTreeMap::new();
    let mut records = Vec::with_capacity(count);
    for entry in &witness.writes {
        if ordinary
            .insert(entry.key.clone(), entry.value.clone())
            .is_some()
        {
            return Err("duplicate ordinary key in institutional original archive".into());
        }
        if entry.key.first() == Some(&INSTITUTIONAL_ACCOUNTING_RECORD_TAG_V1) {
            let record: InstitutionalFeeEvidenceRecordV1 = norito::decode_canonical_with_limits(
                &entry.value,
                norito::canonical_decode_limits(entry.value.len()),
            )
            .map_err(|e| e.to_string())?;
            if record.witness_key().map_err(|e| e.to_string())? != entry.key {
                return Err("institutional archived key does not bind its exact original".into());
            }
            records.push(record);
        }
    }
    records.sort_by(|a, b| a.key().cmp(&b.key()));
    let ordinary = ordinary
        .into_iter()
        .map(|(key, value)| KvPair::new(key, value))
        .collect::<Vec<_>>();
    let target = ordinary
        .iter()
        .find(|entry| entry.key == INSTITUTIONAL_ACCOUNTING_WITNESS_KEY_V1)
        .ok_or("original institutional snapshot disappeared")?;
    let root = crate::exec_witness::smt::compute_post_state_root(&[], &ordinary);
    let proof = InstitutionalFeeEvidenceBlockProofV1 {
        snapshot_witness: InstitutionalFeeEvidenceWitnessProofV1 {
            key: target.key.clone(),
            value: target.value.clone(),
            siblings: sparse_smt_siblings(&ordinary, target)?,
        },
        records,
    };
    proof.verify(root)?;
    Ok((proof, root))
}
