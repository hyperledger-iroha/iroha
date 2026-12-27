//! Export typed World preimages, requiring each to match the stock execution snapshot.
use iroha_core::state::{State, WorldReadOnly};
use iroha_crypto::Hash;
use iroha_data_model::{prelude::Identifiable, sumeragi_finality::WorldStateSnapshotV1};
use mv::storage::StorageReadOnly;
use std::{error::Error, fs, path::Path};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

fn bare<T: norito::SerializePayload>(value: &T) -> Result<Vec<u8>> {
    Ok(norito::codec::encode_bare_with_layout(
        value,
        norito::core::WireLayout::Compact,
    )?)
}

fn digest(value: &[u8]) -> Hash {
    Hash::new_from_chunks(&[
        b"iroha:world-net-delta:value:bare-v1\0",
        value,
        &(value.len() as u64).to_le_bytes(),
    ])
}

fn write(
    out: &Path,
    snapshot: &WorldStateSnapshotV1,
    field: &str,
    key: Option<&[u8]>,
    original: Vec<u8>,
) -> Result<()> {
    let full = format!("world.{field}");
    let kh = key.map(digest);
    let vh = digest(&original);
    let row = snapshot
        .entries
        .iter()
        .find(|r| r.field_id == full && r.key_hash == kh)
        .ok_or_else(|| format!("missing {full}, {kh:?}"))?;
    if row.value_hash != vh {
        return Err(format!("mismatched {full} value {vh} vs {}", row.value_hash).into());
    }
    let directory = out.join(field);
    fs::create_dir_all(&directory)?;
    let stem = kh.map_or_else(|| "cell".to_owned(), |h| h.to_string().to_lowercase());
    if let Some(key) = key {
        fs::write(directory.join(format!("{stem}.key")), key)?;
    }
    fs::write(directory.join(format!("{stem}.bare")), original)?;
    Ok(())
}

pub fn capture(state: &State, output: &Path) -> Result<()> {
    let snapshot = WorldStateSnapshotV1::decode_bounded_canonical(&super::scan_applied(state)?)?;
    let v = state.world_view();
    macro_rules! cells { ($($field:ident),+) => {$(write(output, &snapshot, stringify!($field), None, bare(v.$field())?)?;)+}; }
    macro_rules! tables { ($($field:ident),+) => {$(
        for (key, value) in v.$field().iter() {
            write(output, &snapshot, stringify!($field), Some(&bare(key)?), bare(value)?)?;
        }
    )+}; }
    cells!(
        executor_data_model,
        governance_unlock_stats,
        musubi_registry_policy,
        private_dataspaces,
        privacy_consensus_policy,
        sccp_history,
        soradns_rotation_policy,
        sorafs_pricing,
        sumeragi_amx,
        sumeragi_lanes,
        viral_campaign_budget,
        viral_reward_budget
    );
    tables!(
        account_permissions,
        accounts,
        consensus_keys,
        consensus_keys_by_pk,
        musubi_resolver_index_checkpoints,
        smart_contract_state,
        tx_sequences
    );
    for domain in v.domains_iter() {
        write(
            output,
            &snapshot,
            "domains",
            Some(&bare(domain.id())?),
            bare(domain)?,
        )?;
    }
    Ok(())
}
