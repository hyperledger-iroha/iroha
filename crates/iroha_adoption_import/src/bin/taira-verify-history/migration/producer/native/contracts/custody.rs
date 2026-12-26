//! In-memory inspection of three authenticated predecessor stores. The original
//! bytecode remains immutable. A metadata view is never installation authority.
use super::super::hash;
use super::{
    Addresses, Checked, Image, TAIRA_DISCRIMINANT, canonical, fields, manifest, member, projection,
    storage,
};
use iroha_crypto::Hash;
use iroha_data_model::{
    account::address::ChainDiscriminantGuard,
    smart_contract::{ContractAddress, ContractArtifactId, contract_code_hash},
};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

const IMAGE_PINS: [&str; 3] = [
    "ee6727e11daef90cdbe56b0fa0a954bc8bb639331ddd7e7288a0911064456521",
    "e1b0bb885d98d586fa57e772cef14a35c96286b48dc9e8a2bd7ce1aaa6f41e1b",
    "2e9f97d71c6a58a1676b553e98c8f3324f0e5892686e2dfc073cd88058a84857",
];

/// Private input to an isolated cold read. The code and signed manifests
/// remain authenticated over their original images, including the undo maps.
pub(in super::super) struct Inspection<T = projection::Projection> {
    pub(in super::super) metadata: String,
    pub(in super::super) commitment: [u8; 32],
    pub(in super::super) referenced: usize,
    pub(in super::super) pending: usize,
    pub(in super::super) projection: Checked<T>,
}

// Fixed artifact formats from the pinned archive. Bind the raw ABI to its
// historical header length. This path cannot register an ABI with the VM.
fn identity(key: ContractArtifactId, code: &[u8]) -> Checked<(Hash, usize)> {
    if code.len() < 58
        || code.get(..6) != Some(b"IVM\0\x01\x01")
        || contract_code_hash(code) != key.code_hash
    {
        return Err(1271);
    }
    for (offset, pin) in [
        (
            49,
            "5f98dd8a66200ea0aaf04fad0f92406195c8544fdd3a7e678ac95ba5a8187da0",
        ),
        (
            49,
            "6889ab91f575cbaf6db5fdc5059287e6497ebc0ec5ed2c2652f330384d8961e5",
        ),
        (
            48,
            "8527d77d4e3fa965b9648880ee93656455c9573a956c6b23a800d1090b8f0dd1",
        ),
    ] {
        let abi = &code[offset - 32..offset];
        if hex::encode(hash(abi)) != pin {
            continue;
        }
        if code[offset - 33] != 1 || &code[offset..offset + 4] != b"CNTR" {
            return Err(1272);
        }
        let len = u32::from_le_bytes(
            code[offset + 4..offset + 8]
                .try_into()
                .map_err(|_| 1272u32)?,
        ) as usize;
        if len <= 40
            || len >= code.len() - (offset + 8)
            || &code[offset + 8..offset + 12] != b"NRT0"
        {
            return Err(1272);
        }
        return Ok((
            Hash::prehashed(abi.try_into().map_err(|_| 1272u32)?),
            offset,
        ));
    }
    Err(1272)
}

fn scoped_instances(
    raw: &str,
    artifacts: &BTreeMap<ContractArtifactId, Hash>,
) -> Checked<BTreeMap<ContractAddress, ContractArtifactId>> {
    let top = fields(raw, 0..raw.len())?;
    if top.len() != 2 || &raw[member(&top, "revert")?] != "{}" {
        return Err(1277);
    }
    let mut referenced = BTreeMap::new();
    let rows = fields(raw, member(&top, "blocks")?)?;
    if rows.len() != 13 {
        return Err(1277);
    }
    for (name, span) in rows {
        let address: ContractAddress = name.parse().map_err(|_| 1277u32)?;
        if address.as_ref() != name.as_str() {
            return Err(1277);
        }
        let code: Hash = canonical(&raw[span], 1277)?;
        let key = ContractArtifactId::for_address(&address, code).map_err(|_| 1277u32)?;
        if !artifacts.contains_key(&key) || referenced.insert(address, key).is_some() {
            return Err(1278);
        }
    }
    Ok(referenced)
}

/// Verify immutable originals and bind the complete projected readback.
pub(in super::super) fn inspect(
    codes: &str,
    manifests: &str,
    instances: &str,
    addresses: &Addresses,
) -> Checked<Inspection> {
    read(codes, manifests, instances, addresses, |audit| {
        Ok(audit.summary)
    })
}

/// Generate private signing requests or verify a complete detached response.
/// The exact same source and projection checks run in both directions.
pub(in super::super) fn authors(
    codes: &str,
    manifests: &str,
    instances: &str,
    addresses: &Addresses,
    expected: [u8; 32],
    approvals: Option<&str>,
) -> Checked<String> {
    read(codes, manifests, instances, addresses, |audit| {
        audit.authors(expected, approvals, None)
    })?
    .projection
}

/// Verify signed target stores against the reviewed origin bindings. This
/// checks code and provenance only, never execution or transition authority.
pub(in super::super) fn verify_author_target(
    codes: &str,
    manifests: &str,
    instances: &str,
    addresses: &Addresses,
    expected: [u8; 32],
    approvals: &str,
    target: [&str; 3],
) -> Checked<String> {
    read(codes, manifests, instances, addresses, |audit| {
        audit.authors(expected, Some(approvals), Some(target))
    })?
    .projection
}

fn read<T>(
    codes: &str,
    manifests: &str,
    instances: &str,
    addresses: &Addresses,
    consume: impl FnOnce(projection::Audit) -> Checked<T>,
) -> Checked<Inspection<T>> {
    let _guard = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let mut seal = Sha256::new();
    seal.update(b"iroha:taira:contract-custody-review:v1\0");
    for (text, pin) in [codes, manifests, instances].into_iter().zip(IMAGE_PINS) {
        if text.len() > super::LIMIT || hex::encode(hash(text.as_bytes())) != pin {
            return Err(1270);
        }
        seal.update(hash(text.as_bytes()));
    }
    let mut artifacts = BTreeMap::new();
    let mut originals = BTreeMap::new();
    let mut size = 0usize;
    let read = storage(codes, |image, key: ContractArtifactId, row| {
        if !matches!(image, Image::Current) {
            return Err(1271);
        }
        let raw = row.ok_or(1271u32)?;
        let code: Vec<u8> = canonical(raw, 1271)?;
        size = size.checked_add(code.len()).ok_or(1271u32)?;
        let (abi, header) = identity(key, &code)?;
        originals.insert(key, (header, code));
        if artifacts.insert(key, abi).is_some() {
            return Err(1271);
        }
        Ok((key, Some(raw.to_owned())))
    })?;
    if read != codes || artifacts.len() != 13 || size != 1_282_230 {
        return Err(1273);
    }
    let bindings = scoped_instances(instances, &artifacts)?;
    let referenced: BTreeSet<_> = bindings.values().copied().collect();
    let mut signed = BTreeMap::new();
    let mut detached = BTreeSet::new();
    let mut unbound = artifacts;
    let metadata = storage(manifests, |image, key: ContractArtifactId, row| {
        if !matches!(image, Image::Current) {
            return Err(1273);
        }
        let abi = unbound.remove(&key).ok_or(1273u32)?;
        let raw = row.ok_or(1273u32)?;
        let (view, changed, frame, signer) = manifest::inspect_metadata(raw, key, abi, addresses)?;
        signed.insert(
            key,
            projection::Signed {
                row: hash(raw.as_bytes()),
                signer,
                frame,
                view: canonical(&view, 1275)?,
            },
        );
        if changed {
            detached.insert(key);
        }
        Ok((key, Some(view)))
    })?;
    if !unbound.is_empty()
        || referenced.len() != 10
        || detached.len() != 3
        || !detached.is_subset(&referenced)
    {
        return Err(1279);
    }
    seal.update(hash(metadata.as_bytes()));
    let commitment = seal.finalize().into();
    let projection =
        projection::inspect(commitment, originals, signed, bindings, addresses).and_then(consume);
    Ok(Inspection {
        metadata,
        commitment,
        projection,
        referenced: referenced.len(),
        pending: detached.len(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_model_base::topology::DataSpaceId;
    #[test]
    fn requires_exact_input_even_when_all_tables_are_empty() {
        let empty = r#"{"revert":{},"blocks":{}}"#;
        assert!(matches!(
            inspect(empty, empty, empty, &Addresses::new()),
            Err(1270)
        ));
        assert_eq!(scoped_instances(empty, &BTreeMap::new()), Err(1277));
        let undo = r#"{"revert":{"x":null},"blocks":{}}"#;
        assert_eq!(scoped_instances(undo, &BTreeMap::new()), Err(1277));
    }
    #[test]
    fn a_valid_hash_cannot_admit_a_foreign_header() {
        let mut bytes = [0; 128];
        bytes[..6].copy_from_slice(b"IVM\0\x01\x01");
        bytes[48..52].copy_from_slice(b"CNTR");
        let id = ContractArtifactId::new(DataSpaceId::new(5), contract_code_hash(&bytes));
        assert_eq!(identity(id, &bytes), Err(1272));
        bytes[77] = 1;
        assert_eq!(identity(id, &bytes), Err(1271));
        assert_eq!(identity(id, &bytes[..54]), Err(1271));
    }
}
