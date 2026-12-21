//! Project the TON testnet row selectors and exact H22417 changes offline.
//! Only used in the private executable produced by rules.py.
use super::*;
use iroha_data_model::sumeragi_finality::{KeyedStateRowsV1, MAX_STATE_PROOF_ROWS_V1};

const SETS: &str = "world.sccp_light_client_sets";
const CLIENTS: &str = "world.sccp_light_clients";
// Independent NPoS continuation through H22417. This is the successor
// execution commitment. The published predecessor is a different root.
const ROOT: &str = "0525b4c7061c49025aef00167050214bbc945a8f4e5537bbadd2408b7d369ce6";
const HEADER: &str = "933201629c1cf0b5fc576a3d0f69780e518eff6b3a3563393bcbbaf37b8bd049";
const SCHEMA: &str = "98ffd4857dce82ba4ee9b6b9e5e4a36c9c56a0910e4a745032b7bb4ac6dd6092";
const H22416_SETS: &str = "2199a304edd77a0ed33a2bf473dbf4cd288ffa167e8b3029c0084b34b3f78b71";
pub(super) const MAX_BATCH: usize = 512 * 1024;
pub(super) const MAX_BYTES: usize = 2 + 15 * (MAX_BATCH + 4);
const EVERY_GROUP: u16 = (1 << 15) - 1;

#[derive(norito::derive::JsonSerialize)]
pub(super) struct Coverage {
    rows: Vec<Selector>,
    unchanged: usize,
    superseded: u64,
    opened: Vec<u64>,
    prior_inventory_sha256: String,
    changes: Vec<Change>,
    proofs: Option<Verified>,
}

#[derive(norito::derive::JsonSerialize)]
struct Change {
    set_id: u64,
    previous_sha256: Option<String>,
    resulting_sha256: String,
    superseded_at_source_ms: Option<u64>,
}

#[derive(norito::derive::JsonSerialize)]
pub(super) struct Verified {
    block: String,
    root: String,
    schema: String,
    batch_count: usize,
    group_mask: u16,
    complete: bool,
    set_count: usize,
    client_count: usize,
    negative_controls: usize,
    batch_digests_sha256: String,
}

#[derive(norito::derive::JsonSerialize)]
struct Selector {
    table: String,
    key_hex: String,
}

pub(super) fn project(
    before: &BTreeMap<u64, SccpLcConsensusSetV1>,
    after: &View,
) -> Check<Coverage> {
    let (&superseded, prior) = before.last_key_value().ok_or(())?;
    require(superseded == 105_454_866 && before.len() == 446 && prior.is_current())?;
    let mut hashes = Sha256::new();
    for row in before.values() {
        hashes.update(Sha256::digest(encode_adaptive(row)));
    }
    let prior_inventory_sha256 = hex::encode(hashes.finalize());
    require(prior_inventory_sha256 == H22416_SETS)?;
    let mut rows = Vec::new();
    let mut changes = Vec::new();
    let mut unchanged = 0;
    let mut opened = Vec::new();
    for (&id, row) in &after.sets {
        if id == superseded {
            let mut expected = prior.clone();
            expected.superseded_at_source_ms = Some(row.superseded_at_source_ms.ok_or(())?);
            require(expected == *row)?;
        } else if id < superseded {
            require(before.get(&id) == Some(row))?;
            unchanged += 1;
        } else {
            opened.push(id);
        }
        if id >= superseded {
            changes.push(Change {
                set_id: id,
                previous_sha256: before.get(&id).map(|v| digest(&encode_adaptive(v))),
                resulting_sha256: digest(&encode_adaptive(row)),
                superseded_at_source_ms: row.superseded_at_source_ms,
            });
        }
        rows.push(Selector {
            table: SETS.to_owned(),
            key_hex: hex::encode(encode_adaptive(&(TON, id))),
        });
    }
    require(unchanged == 445 && opened == [105_463_128, 105_463_880] && after.sets.len() == 448)?;
    rows.push(Selector {
        table: CLIENTS.to_owned(),
        key_hex: hex::encode(encode_adaptive(&TON)),
    });
    rows.sort_unstable_by(|a, b| (&a.table, &a.key_hex).cmp(&(&b.table, &b.key_hex)));
    Ok(Coverage {
        rows,
        unchanged,
        superseded,
        opened,
        prior_inventory_sha256,
        changes,
        proofs: None,
    })
}

impl Coverage {
    pub(super) fn verify(&mut self, view: &View, mut wire: &[u8], partial: bool) -> Check<()> {
        // Partial observations must explicitly name a proper nonempty subset
        // of the independently projected batches. Full coverage never accepts
        // an abbreviated response or a caller-supplied set of table keys.
        let mask = if partial {
            let (bits, tail) = wire.split_at_checked(2).ok_or(())?;
            wire = tail;
            let bits = u16::from_le_bytes(bits.try_into().map_err(|_| ())?);
            require(bits > 0 && bits < EVERY_GROUP)?;
            bits
        } else {
            EVERY_GROUP
        };
        let mut root = [0_u8; 32];
        hex::decode_to_slice(ROOT, &mut root).map_err(|_| ())?;
        let mut wrong_root = root;
        wrong_root[0] ^= 1;
        let mut expected = BTreeMap::new();
        for (&id, set) in &view.sets {
            let key = (SETS, encode_adaptive(&(TON, id)));
            require(expected.insert(key, encode_adaptive(set)).is_none())?;
        }
        expected.insert(
            (CLIENTS, encode_adaptive(&TON)),
            encode_adaptive(&view.client.ok_or(())?),
        );
        require(expected.len() == 449 && self.rows.len() == expected.len())?;
        let mut hashes = Sha256::new();
        let mut batches = 0;
        let mut checked = 0;
        let expected: Vec<_> = expected.into_iter().collect();
        for (index, (keys, wanted)) in self
            .rows
            .chunks(MAX_STATE_PROOF_ROWS_V1)
            .zip(expected.chunks(MAX_STATE_PROOF_ROWS_V1))
            .enumerate()
        {
            if mask & (1 << index) == 0 {
                continue;
            }
            let (size, tail) = wire.split_at_checked(4).ok_or(())?;
            let size = u32::from_le_bytes(size.try_into().map_err(|_| ())?) as usize;
            require((1..=MAX_BATCH).contains(&size))?;
            let (raw, next) = tail.split_at_checked(size).ok_or(())?;
            wire = next;
            let batch: KeyedStateRowsV1 = norito::decode_canonical_with_limits(
                raw,
                norito::canonical_decode_limits(raw.len()),
            )
            .map_err(|_| ())?;
            require(
                norito::encode_canonical(&batch).map_err(|_| ())? == raw
                    && batch.height == 22_417
                    && hex::encode(batch.block_hash.as_ref()) == HEADER
                    && hex::encode(batch.schema_hash) == SCHEMA
                    && batch.rows.len() == keys.len(),
            )?;
            for ((row, key), ((table, bytes), expected_value)) in
                batch.rows.iter().zip(keys).zip(wanted)
            {
                let mut value = expected_value.clone();
                require(
                    key.table == *table
                        && key.key_hex == hex::encode(bytes)
                        && row.position.table == *table
                        && &row.position.key == bytes
                        && row.value.as_deref() == Some(value.as_slice()),
                )?;
                let verify = |root, bytes: &[u8]| {
                    row.witness
                        .verify(&batch.schema_hash, root, &row.position, Some(bytes))
                };
                require(verify(&root, &value) && !verify(&wrong_root, &value))?;
                *value.last_mut().ok_or(())? ^= 1;
                require(!verify(&root, &value))?;
                checked += 1;
            }
            hashes.update(Sha256::digest(raw));
            batches += 1;
        }
        let client_count = usize::from(mask & (1 << 14) != 0);
        let set_count = (mask & ((1 << 14) - 1)).count_ones() as usize * MAX_STATE_PROOF_ROWS_V1;
        require(
            wire.is_empty()
                && checked == set_count + client_count
                && batches == mask.count_ones() as usize,
        )?;
        require(if partial {
            checked < 449
        } else {
            checked == 449 && batches == 15
        })?;
        self.proofs = Some(Verified {
            block: HEADER.to_owned(),
            root: ROOT.to_owned(),
            schema: SCHEMA.to_owned(),
            batch_count: batches,
            group_mask: mask,
            complete: !partial,
            set_count,
            client_count,
            negative_controls: 2 * checked,
            batch_digests_sha256: hex::encode(hashes.finalize()),
        });
        Ok(())
    }
}
