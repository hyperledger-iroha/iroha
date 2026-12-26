//! Disposable code, manifest, and instance projection for custody inspection.
//! Never enter the VM or place these unsigned drafts in World. The predecessor
//! caps are required evidence outside the current ordinary artifact format.
use super::{Addresses, Checked, TAIRA_DISCRIMINANT};
use iroha_crypto::Hash;
use iroha_data_model::smart_contract::{
    ContractAddress, ContractArtifactId as Key, contract_code_hash, manifest::ContractManifest,
};
use ivm_abi::{IvmProfileId, metadata::ProgramMetadata};
use ivm_artifact_admission::{
    MAX_CONTRACT_IMAGE_BYTES, verify_contract_artifact as ordinary,
    verify_contract_artifact_with_declared_profile as declared,
};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

#[path = "projection/authors.rs"]
mod authors;
#[path = "projection/interface.rs"]
mod interface;
#[path = "projection/literals.rs"]
mod literals;
#[path = "projection/words.rs"]
mod words;

/// Authenticated row digest, exact signing frame, and callback-rekeyed view.
pub(super) struct Signed {
    pub(super) row: [u8; 32],
    pub(super) frame: Vec<u8>,
    pub(super) signer: iroha_crypto::PublicKey,
    pub(super) view: ContractManifest,
}

/// The only output of a custody rehearsal. Admission of serialized
/// instruction bytes confers neither installation nor signer authority.
pub(in super::super) struct Projection {
    pub(in super::super) commitment: [u8; 32],
    pub(in super::super) bound_commitment: [u8; 32],
    pub(in super::super) code: usize,
    pub(in super::super) manifests: usize,
    pub(in super::super) distinct: usize,
    pub(in super::super) bindings: usize,
    pub(in super::super) bound: usize,
    pub(in super::super) unbound: usize,
    pub(in super::super) caps: usize,
    pub(in super::super) unmapped_literals: usize,
}

#[derive(PartialEq, Eq)]
struct Draft {
    code: Vec<u8>,
    manifest: ContractManifest,
    limit: u64,
    unmapped: usize,
}

fn limit(old: &[u8], header: usize, current: &[u8]) -> Checked<u64> {
    if current.len() != 48
        || old.len() < header
        || !matches!(header, 48 | 49)
        || old[..7] != current[..7]
    {
        return Err(1518);
    }
    if header == 48 {
        if old[..16] != current[..16] {
            return Err(1518);
        }
        return Ok(0);
    }
    let cap = u64::from_le_bytes(old[8..16].try_into().map_err(|_| 1518u32)?);
    if old[7] != 0 || cap == 0 {
        return Err(1518);
    }
    let mut exact = current.to_vec();
    exact[7..15].copy_from_slice(&cap.to_le_bytes());
    // Never silently reinterpret a cycle budget as an ordinary C10 trace
    // bound. Refuse this review if the admission rules themselves change.
    if ProgramMetadata::parse_header(&exact).is_ok() {
        return Err(1518);
    }
    Ok(cap)
}

fn project(old: &[u8], header: usize, source: &Signed, addresses: &Addresses) -> Checked<Draft> {
    let mut code = ProgramMetadata::default().encode();
    let limit = limit(old, header, &code)?;
    let profile = IvmProfileId::C10_ABI_V1;
    let previous = &old[header - 32..header];
    if old.len() as u64 > MAX_CONTRACT_IMAGE_BYTES
        || old.get(header..header + 4) != Some(b"CNTR")
        || old[header - 33] != 1
        || previous == profile.abi_hash()
        || ordinary(old).is_ok()
        || declared(old).is_ok()
    {
        return Err(1519);
    }
    let length = u32::from_le_bytes(
        *old.get(header + 4..)
            .and_then(|b| b.first_chunk::<4>())
            .ok_or(1520u32)?,
    ) as usize;
    let end = (header + 8).checked_add(length).ok_or(1520u32)?;
    let frame = old.get(header + 8..end).ok_or(1520u32)?;
    let view = norito::encode_canonical(&source.view.signature_payload()).map_err(|_| 1521u32)?;
    let mut iface = interface::project(frame, &source.frame, &view)?;
    if previous != iface.abi_hash
        || source.view.abi_hash != Some(Hash::prehashed(iface.abi_hash))
        || source.view.code_hash != Some(contract_code_hash(old))
        || source.view.compiler_fingerprint.as_ref() != Some(&iface.compiler_fingerprint)
    {
        return Err(1522);
    }
    iface.abi_hash = profile.abi_hash();
    iface
        .compiler_fingerprint
        .push_str("+offline-c10-migration-experiment");
    let encoded = norito::encode_canonical(&iface).map_err(|_| 1523u32)?;
    code.extend_from_slice(b"CNTR");
    code.extend_from_slice(
        &u32::try_from(encoded.len())
            .map_err(|_| 1523u32)?
            .to_le_bytes(),
    );
    code.extend_from_slice(&encoded);
    let (start, unmapped) = literals::project(old, end, header, addresses, &mut code)?;
    let offset = code.len();
    code.extend_from_slice(&words::project(&old[start..], header == 49)?);
    let admitted = ordinary(&code).map_err(|_| 1524u32)?;
    let checked = declared(&code).map_err(|_| 1525u32)?;
    let key = contract_code_hash(&code);
    for verified in [&admitted, &checked] {
        if verified.profile != profile
            || verified.code_hash != key
            || verified.code_offset != offset
            || verified.contract_interface != iface
            || verified.manifest.provenance.is_some()
        {
            return Err(1526);
        }
    }
    let mut manifest = source.view.clone();
    manifest.provenance = None;
    manifest.code_hash = Some(key);
    manifest.abi_hash = Some(Hash::prehashed(iface.abi_hash));
    manifest.compiler_fingerprint = Some(iface.compiler_fingerprint);
    if !manifest.same_signed_content(&admitted.manifest)
        || !manifest.same_signed_content(&checked.manifest)
    {
        return Err(1527);
    }
    Ok(Draft {
        code,
        manifest,
        limit,
        unmapped,
    })
}

// Same pair format as the independent archived reader. The extra outer
// commitment below also includes signed rows, scopes and instance bindings.
fn pair(header: usize, limit: u64, old: &[u8], new: &[u8]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(b"taira:isolated-contract-experiment:v1\0");
    h.update([header as u8]);
    h.update(limit.to_le_bytes());
    for bytes in [old, new] {
        h.update((bytes.len() as u64).to_le_bytes());
        h.update(contract_code_hash(bytes).as_ref());
        h.update(Sha256::digest(bytes));
    }
    h.finalize().into()
}

// The historical ABI can be the only difference between an unbound
// registration and a deployed image. Preserve both provenance records in
// the source map. Share only identical drafts and never merge active keys.
fn index(
    drafts: &mut BTreeMap<Key, Draft>,
    active: &mut BTreeSet<Key>,
    target: Key,
    draft: Draft,
    bound: bool,
) -> Checked<()> {
    use std::collections::btree_map::Entry;
    if bound && active.contains(&target) {
        return Err(1529);
    }
    match drafts.entry(target) {
        Entry::Vacant(entry) => {
            entry.insert(draft);
        }
        Entry::Occupied(entry) if entry.get() == &draft => {}
        Entry::Occupied(_) => return Err(1529),
    }
    if bound {
        active.insert(target);
    }
    Ok(())
}

/// Ephemeral, private input to one of the two review modes. Neither code nor
/// a signed deployment can be returned by either mode.
pub(super) struct Audit {
    pub(super) summary: Projection,
    signed: BTreeMap<Key, Signed>,
    drafts: BTreeMap<Key, Draft>,
    targets: BTreeMap<Key, Key>,
    bindings: BTreeMap<ContractAddress, Key>,
}

pub(super) fn inspect(
    custody: [u8; 32],
    originals: BTreeMap<Key, (usize, Vec<u8>)>,
    signed: BTreeMap<Key, Signed>,
    bindings: BTreeMap<ContractAddress, Key>,
    addresses: &Addresses,
) -> Checked<Audit> {
    if originals.is_empty() || !originals.keys().eq(signed.keys()) {
        return Err(1528);
    }
    let bound: BTreeSet<_> = bindings.values().copied().collect();
    let mut drafts = BTreeMap::new();
    let mut active = BTreeSet::new();
    let mut targets = BTreeMap::new();
    for (source, (header, old)) in &originals {
        if source.code_hash != contract_code_hash(old) {
            return Err(1528);
        }
        let draft = project(old, *header, &signed[source], addresses)?;
        let target = Key::new(source.dataspace_id, contract_code_hash(&draft.code));
        if originals.contains_key(&target) {
            return Err(1529);
        }
        index(
            &mut drafts,
            &mut active,
            target,
            draft,
            bound.contains(source),
        )?;
        targets.insert(*source, target);
    }
    let mut seal = Sha256::new();
    seal.update(b"iroha:taira:contract-projection:v1\0");
    seal.update(custody);
    seal.update((targets.len() as u64).to_le_bytes());
    seal.update((drafts.len() as u64).to_le_bytes());
    let mut referenced = Sha256::new();
    for (source, target) in &targets {
        let (header, old) = &originals[source];
        let draft = &drafts[target];
        let digest = pair(*header, draft.limit, old, &draft.code);
        if bound.contains(source) {
            referenced.update(digest);
        }
        seal.update(source.dataspace_id.as_u64().to_le_bytes());
        seal.update(source.code_hash.as_ref());
        seal.update(target.code_hash.as_ref());
        seal.update(digest);
        seal.update(signed[source].row);
        seal.update(Sha256::digest(&signed[source].frame));
        let body =
            norito::encode_canonical(&draft.manifest.signature_payload()).map_err(|_| 1530u32)?;
        seal.update(Sha256::digest(body));
        seal.update((draft.unmapped as u64).to_le_bytes());
    }
    let mut instances = BTreeMap::new();
    seal.update((bindings.len() as u64).to_le_bytes());
    for (address, source) in &bindings {
        let target = *targets.get(source).ok_or(1531u32)?;
        if Key::for_address(address, target.code_hash).map_err(|_| 1531u32)? != target {
            return Err(1531);
        }
        let literal = address.as_ref().as_bytes();
        seal.update((literal.len() as u64).to_le_bytes());
        seal.update(literal);
        seal.update(source.code_hash.as_ref());
        seal.update(target.code_hash.as_ref());
        instances.insert(address, target.code_hash);
    }
    let summary = Projection {
        commitment: seal.finalize().into(),
        bound_commitment: referenced.finalize().into(),
        code: targets.len(),
        distinct: drafts.len(),
        manifests: signed.len(),
        bindings: instances.len(),
        bound: bound.len(),
        unbound: targets.len() - bound.len(),
        caps: targets
            .values()
            .filter(|key| drafts[key].limit != 0)
            .count(),
        unmapped_literals: targets.values().map(|key| drafts[key].unmapped).sum(),
    };
    Ok(Audit {
        summary,
        signed,
        drafts,
        targets,
        bindings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shared_registration_preserves_one_active_key_and_rejects_divergence() {
        use iroha_model_base::topology::DataSpaceId;
        let key = Key::new(DataSpaceId::new(0), contract_code_hash(b"shared"));
        let make = || Draft {
            code: b"shared".to_vec(),
            limit: 10,
            unmapped: 0,
            manifest: ContractManifest {
                seiyaku_name: None,
                code_hash: Some(key.code_hash),
                abi_hash: None,
                compiler_fingerprint: None,
                features_bitmap: None,
                access_set_hints: None,
                permissions: vec![],
                events: vec![],
                entrypoints: None,
                states: None,
                error_types: None,
                enum_types: vec![],
                error_messages: None,
                kotoba: None,
                provenance: None,
            },
        };
        for first_bound in [false, true] {
            let mut drafts = BTreeMap::new();
            let mut active = BTreeSet::new();
            index(&mut drafts, &mut active, key, make(), first_bound).unwrap();
            index(&mut drafts, &mut active, key, make(), !first_bound).unwrap();
            assert_eq!(drafts.len(), 1);
            assert_eq!(active, BTreeSet::from([key]));
            assert_eq!(
                index(&mut drafts, &mut active, key, make(), true),
                Err(1529)
            );
            let mut changed = make();
            changed.manifest.features_bitmap = Some(0);
            for different in [
                Draft { limit: 0, ..make() },
                Draft {
                    code: b"other".to_vec(),
                    ..make()
                },
                changed,
            ] {
                assert_eq!(
                    index(&mut drafts, &mut active, key, different, false),
                    Err(1529)
                );
                assert!(drafts[&key] == make());
                assert_eq!(active, BTreeSet::from([key]));
            }
        }
    }

    #[test]
    fn cannot_remove_a_budget_or_relabel_an_ordinary_header() {
        let current = ProgramMetadata::default().encode();
        let mut old = current.clone();
        old.insert(7, 0);
        assert_eq!(limit(&old, 49, &current), Err(1518));
        old[8] = 42;
        assert_eq!(limit(&old, 49, &current), Ok(42));
        assert_eq!(limit(&old, 48, &current), Err(1518));
        old[7] = 1;
        assert_eq!(limit(&old, 49, &current), Err(1518));
        assert_eq!(limit(&[], 49, &current), Err(1518));
        assert_eq!(limit(&current, 48, &current), Ok(0));
    }
    #[test]
    fn custody_pair_binds_both_images_header_and_budget() {
        let sealed = pair(49, 2, b"old", b"new");
        assert_ne!(sealed, pair(48, 2, b"old", b"new"));
        assert_ne!(sealed, pair(49, 0, b"old", b"new"));
        assert_ne!(sealed, pair(49, 2, b"Old", b"new"));
        assert_ne!(sealed, pair(49, 2, b"old", b"New"));
    }
}
