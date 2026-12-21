//! Preserve Orchard and Ironwood pools and all public state as the account wire format
//! changes. Reconstruct both old hash preimages from the reserve's authenticated
//! controller and complete asset identity before deriving either new reference.
//! No historical proof, root or verified statement is recalculated.
use super::super::{TAIRA_DISCRIMINANT, triggers::filters::RetiredAsset};
use super::{Addresses, Checked, Image, LIMIT, canonical, storage};
use iroha_adoption_import::{decode_retired_literal, retired_controller};
use iroha_core_privacy::privacy_state::{
    PrivacyCommitmentKeyV1 as Key, PrivacyNullifierKeyV1 as Nullifier,
    PrivacyPublicReserveOwnerV1 as Owner, PrivacyRootHeadKeyV1 as Head,
    PrivacyRootHeadRecordV1 as HeadRecord, PrivacyRootKeyV1 as Root,
    PrivacyRootProvenanceV1 as Provenance, PrivacyStateItemRecordV1 as Item,
};
use iroha_crypto::blake3_256;
use iroha_data_model::{
    account::{AccountController, AccountId},
    asset::{AssetBalanceScope, AssetDefinitionId, AssetId},
    privacy::{
        PRIVACY_IRONWOOD_POOL_BOOTSTRAP_DIGEST_DOMAIN_V1,
        PRIVACY_ORCHARD_POOL_BOOTSTRAP_DIGEST_DOMAIN_V1,
        PrivacyIronwoodPoolBootstrapV1 as Ironwood, PrivacyNamespaceScopeV1,
        PrivacyOrchardPoolBootstrapDigestV1 as Digest, PrivacyOrchardPoolBootstrapV1 as Bootstrap,
        PrivacyPoolIdV1, PrivacyRootV1, PrivacyRuntimeNamespaceV1 as Namespace,
        PrivacyRuntimeProtocolIdV1 as Protocol,
    },
};
use iroha_primitives::numeric::Quantity;
use norito::{
    codec::Encode,
    derive::{JsonDeserialize, JsonSerialize},
    json,
};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Encode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::privacy::PrivacyOrchardPoolBootstrapV1")]
struct LegacyBootstrap {
    pool_id: PrivacyPoolIdV1,
    asset_definition_id: AssetDefinitionId,
    public_balance_scope: AssetBalanceScope,
    reserve_account: AccountController,
}
// At 96a31615f5^ the AccountId payload delegated directly to AccountController.
// The two bootstraps had identical fields but distinct canonical frame names.
#[derive(Encode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::privacy::PrivacyIronwoodPoolBootstrapV1")]
struct LegacyIronwood {
    pool_id: PrivacyPoolIdV1,
    asset_definition_id: AssetDefinitionId,
    public_balance_scope: AssetBalanceScope,
    reserve_account: AccountController,
}
#[derive(JsonDeserialize, JsonSerialize)]
struct State {
    bootstrap_digest: Digest,
    asset_definition_id: AssetDefinitionId,
    public_balance_scope: AssetBalanceScope,
    reserve_account: String,
    epoch: u64,
    root: PrivacyRootV1,
    tree_size: u64,
    leaf: Option<[u8; 32]>,
    ommers: Vec<[u8; 32]>,
}
#[derive(JsonDeserialize, JsonSerialize)]
#[norito(tag = "origin", content = "record", deny_unknown_fields)]
enum LegacyItem {
    OrchardPoolState {
        state: State,
    },
    PublicReserveCustody {
        reserve_asset_id: String,
        owner: Owner,
        funded_allowance: Quantity,
    },
}
fn retired_digest(bootstrap: &impl norito::NoritoSerialize, domain: &[u8]) -> Checked<Digest> {
    let bytes = norito::encode_canonical(bootstrap).map_err(|_| 930u32)?;
    let mut input = domain.to_vec();
    input.extend_from_slice(
        &u64::try_from(bytes.len())
            .map_err(|_| 930u32)?
            .to_le_bytes(),
    );
    input.extend_from_slice(&bytes);
    Ok(Digest::new(blake3_256(input)))
}
fn retired_asset_digest(asset: &RetiredAsset) -> Checked<[u8; 32]> {
    let mut input = b"iroha:privacy:public-reserve-asset:v1".to_vec();
    input.extend(norito::encode_canonical(asset).map_err(|_| 931u32)?);
    Ok(blake3_256(input))
}

struct Binding {
    prior: Digest,
    current: Digest,
    address: String,
    reserve: AssetId,
    next: Key,
}
impl Binding {
    fn new(namespace: Namespace, state: &State, addresses: &Addresses) -> Checked<(Key, Self)> {
        let PrivacyNamespaceScopeV1::Pool(pool) = namespace.scope() else {
            return Err(932);
        };
        let account = addresses.get(&state.reserve_account).ok_or(933u32)?;
        let id = AccountId::parse_encoded(account).map_err(|_| 934u32)?;
        if &id.to_string() != account {
            return Err(934);
        }
        let retired = decode_retired_literal(&state.reserve_account, TAIRA_DISCRIMINANT)
            .map_err(|_| 935u32)?;
        let old = retired_controller(&retired).map_err(|_| 935u32)?;
        // Core stores both families as OrchardPoolState and uses the Orchard
        // digest carrier for both. Only the committed namespace selects a
        // bootstrap. A digest failure must never retry a different protocol.
        let prior = match namespace.protocol_id() {
            Protocol::OrchardHalo2ActionsV1 => retired_digest(
                &LegacyBootstrap {
                    pool_id: pool.pool_id,
                    asset_definition_id: state.asset_definition_id.clone(),
                    public_balance_scope: state.public_balance_scope,
                    reserve_account: old.clone(),
                },
                PRIVACY_ORCHARD_POOL_BOOTSTRAP_DIGEST_DOMAIN_V1,
            )?,
            Protocol::IronwoodHalo2ActionsV1 => retired_digest(
                &LegacyIronwood {
                    pool_id: pool.pool_id,
                    asset_definition_id: state.asset_definition_id.clone(),
                    public_balance_scope: state.public_balance_scope,
                    reserve_account: old.clone(),
                },
                PRIVACY_IRONWOOD_POOL_BOOTSTRAP_DIGEST_DOMAIN_V1,
            )?,
            _ => return Err(938),
        };
        if prior != state.bootstrap_digest {
            return Err(936);
        }
        let current = match namespace.protocol_id() {
            Protocol::OrchardHalo2ActionsV1 => {
                let bootstrap = Bootstrap::new(
                    pool.pool_id,
                    state.asset_definition_id.clone(),
                    state.public_balance_scope,
                    id.clone(),
                )
                .map_err(|_| 937u32)?;
                if namespace != bootstrap.namespace() {
                    return Err(938);
                }
                bootstrap.digest().map_err(|_| 939u32)?
            }
            Protocol::IronwoodHalo2ActionsV1 => {
                let bootstrap = Ironwood::new(
                    pool.pool_id,
                    state.asset_definition_id.clone(),
                    state.public_balance_scope,
                    id.clone(),
                )
                .map_err(|_| 937u32)?;
                if namespace != bootstrap.namespace() {
                    return Err(938);
                }
                Digest::new(*bootstrap.digest().map_err(|_| 939u32)?.as_bytes())
            }
            _ => return Err(938),
        };
        let original_key = Key::PublicReserveCustody {
            protocol_id: namespace.protocol_id(),
            reserve_asset_digest: retired_asset_digest(&RetiredAsset {
                account: old,
                definition: state.asset_definition_id.clone(),
                scope: state.public_balance_scope,
            })?,
        };
        let reserve = AssetId::with_scope(
            state.asset_definition_id.clone(),
            id,
            state.public_balance_scope,
        );
        let next =
            Key::public_reserve_custody(namespace.protocol_id(), &reserve).map_err(|_| 940u32)?;
        Ok((
            original_key,
            Self {
                prior,
                current,
                address: state.reserve_account.clone(),
                reserve,
                next,
            },
        ))
    }
    fn rebind(&self, digest: &mut Digest) -> Checked<()> {
        if self.prior != *digest {
            return Err(941);
        }
        *digest = self.current;
        Ok(())
    }
    fn provenance(&self, p: &mut Provenance) -> Checked<()> {
        match p {
            Provenance::OrchardPoolBootstrap {
                bootstrap_digest, ..
            }
            | Provenance::OrchardPoolSuccessor {
                bootstrap_digest, ..
            } => self.rebind(bootstrap_digest),
            _ => Err(942),
        }
    }
}

fn encode(v: &impl json::JsonSerialize) -> Checked<String> {
    json::to_json_bounded(v, LIMIT).map_err(|_| 943)
}

fn needs_binding(protocol: Protocol) -> bool {
    matches!(
        protocol,
        Protocol::OrchardHalo2ActionsV1 | Protocol::IronwoodHalo2ActionsV1
    )
}

// Unaffected protocols keep their exact native rows. A pool binding failure
// must never route a record through this path.
fn unchanged_item(
    raw: Option<&str>,
    commitment: Option<Key>,
    addresses: &Addresses,
) -> Checked<Option<String>> {
    let Some(raw) = raw else { return Ok(None) };
    let item: Item = canonical(raw, 1131)?;
    item.validate().map_err(|_| 1131u32)?;
    if matches!(
        item,
        Item::OrchardPoolState { .. } | Item::OrchardVerifiedNullifier { .. }
    ) {
        return Err(1131);
    }
    if let Some((asset, owner)) = item.public_reserve_custody_ref() {
        let account = asset.account().to_string();
        let key = Key::public_reserve_custody(owner.protocol_id(), asset).map_err(|_| 1132u32)?;
        if commitment != Some(key) || !addresses.values().any(|a| a == &account) {
            return Err(1132);
        }
    } else if matches!(commitment, Some(Key::PublicReserveCustody { .. })) {
        return Err(1132);
    }
    Ok(Some(raw.to_owned()))
}

// Record the projected rows while reading the canonical storage envelope.
// The sparse undo map replaces or removes rows in the current image.
struct History<K, V> {
    current: BTreeMap<K, V>,
    undo: BTreeMap<K, Option<V>>,
}

impl<K: json::JsonKeyCodec + Ord + Copy, V: json::JsonSerialize> History<K, V> {
    fn project(
        raw: &str,
        mut project: impl FnMut(K, &str) -> Checked<V>,
    ) -> Checked<(String, Self)> {
        let mut current = BTreeMap::new();
        let mut undo = BTreeMap::new();
        let text = storage(raw, |image, key, raw| {
            let row = raw.map(|s| project(key, s)).transpose()?;
            let encoded = row.as_ref().map(encode).transpose()?;
            match image {
                Image::Current => {
                    current.insert(key, row.ok_or(1137u32)?);
                }
                Image::Undo => {
                    undo.insert(key, row);
                }
            }
            Ok((key, encoded))
        })?;
        Ok((text, Self { current, undo }))
    }

    fn rollback(mut self) -> BTreeMap<K, V> {
        for (key, previous) in self.undo {
            if let Some(row) = previous {
                self.current.insert(key, row);
            } else {
                self.current.remove(&key);
            }
        }
        self.current
    }
}

fn check_heads(
    roots: &BTreeMap<Root, Provenance>,
    heads: &BTreeMap<Head, HeadRecord>,
) -> Checked<()> {
    let mut epochs: BTreeMap<_, BTreeSet<u64>> = BTreeMap::new();
    for key in roots.keys() {
        let id = Head::new(key.namespace(), key.role()).map_err(|_| 1140u32)?;
        let head = heads.get(&id).ok_or(1141u32)?;
        if key.epoch() > head.epoch() {
            return Err(1142);
        }
        if !epochs.entry(id).or_default().insert(key.epoch()) {
            return Err(1145);
        }
    }
    for (id, head) in heads {
        let key =
            Root::new(id.namespace(), id.role(), head.epoch(), head.root()).map_err(|_| 1143u32)?;
        if roots.get(&key) != Some(head.provenance())
            || epochs.get(id).map(BTreeSet::len) != Some(head.retained_root_count() as usize)
        {
            return Err(1144);
        }
    }
    Ok(())
}

pub(super) fn convert(
    commitments: &str,
    roots: &str,
    nullifiers: &str,
    heads: &str,
    addresses: &Addresses,
) -> Checked<[String; 4]> {
    let mut links = BTreeMap::new();
    let mut keys = BTreeMap::new();
    // Build the mapping before processing any tombstone. Never guess the
    // predecessor of a removed key from a balance or a matching amount.
    storage(commitments, |_, key: Key, raw| {
        if let (Key::OrchardPoolState { namespace }, Some(row)) = (key, raw) {
            let LegacyItem::OrchardPoolState { state } = canonical(row, 944)? else {
                return Err(945);
            };
            let (old, link) = Binding::new(namespace, &state, addresses)?;
            if keys
                .insert(old, namespace)
                .is_some_and(|prior| prior != namespace)
            {
                return Err(946);
            }
            let prior = link.prior;
            if links
                .insert(namespace, link)
                .is_some_and(|other| other.prior != prior)
            {
                return Err(947);
            }
        }
        Ok((key, raw.map(str::to_owned)))
    })?;
    let get = |namespace| links.get(&namespace).ok_or(948u32);
    let commitments = storage(commitments, |_, key: Key, raw| {
        if !needs_binding(key.protocol_id()) {
            return Ok((key, unchanged_item(raw, Some(key), addresses)?));
        }
        let (link, target) = match key {
            Key::OrchardPoolState { namespace } => (get(namespace)?, key),
            Key::PublicReserveCustody { .. } => {
                let link = get(*keys.get(&key).ok_or(949u32)?)?;
                (link, link.next)
            }
            _ => return Err(950),
        };
        let Some(raw) = raw else {
            return Ok((target, None));
        };
        let mut row: LegacyItem = canonical(raw, 951)?;
        match (&mut row, key) {
            (LegacyItem::OrchardPoolState { state }, Key::OrchardPoolState { .. }) => {
                link.rebind(&mut state.bootstrap_digest)?;
                state.reserve_account = link.reserve.account().to_string();
            }
            (
                LegacyItem::PublicReserveCustody {
                    reserve_asset_id,
                    owner:
                        Owner::Orchard {
                            namespace,
                            bootstrap_digest,
                        },
                    ..
                },
                Key::PublicReserveCustody { .. },
            ) => {
                let new = link.reserve.canonical_literal();
                let (def, rest) = new.split_once('#').ok_or(952u32)?;
                let suffix = rest
                    .strip_prefix(&link.reserve.account().to_string())
                    .ok_or(952u32)?;
                if keys.get(&key) != Some(namespace)
                    || *reserve_asset_id != format!("{def}#{}{suffix}", link.address)
                {
                    return Err(953);
                }
                link.rebind(bootstrap_digest)?;
                *reserve_asset_id = new;
            }
            _ => return Err(954),
        }
        let value = encode(&row)?;
        let item: Item = canonical(&value, 955)?;
        item.validate().map_err(|_| 956u32)?;
        Ok((target, Some(value)))
    })?;
    let nullifiers = storage(nullifiers, |_, key: Nullifier, raw| {
        let Nullifier::OrchardNullifier { namespace, .. } = key else {
            return Ok((key, unchanged_item(raw, None, addresses)?));
        };
        let link = get(namespace)?;
        let Some(raw) = raw else {
            return Ok((key, None));
        };
        let mut row: Item = canonical(raw, 959)?;
        let Item::OrchardVerifiedNullifier {
            bootstrap_digest, ..
        } = &mut row
        else {
            return Err(960);
        };
        link.rebind(bootstrap_digest)?;
        row.validate().map_err(|_| 1131u32)?;
        Ok((key, Some(encode(&row)?)))
    })?;
    let (roots, history) = History::project(roots, |key: Root, raw| {
        let mut row: Provenance = canonical(raw, 957)?;
        if needs_binding(key.namespace().protocol_id()) {
            get(key.namespace())?.provenance(&mut row)?;
        } else if matches!(
            row,
            Provenance::OrchardPoolBootstrap { .. } | Provenance::OrchardPoolSuccessor { .. }
        ) {
            return Err(942);
        }
        row.validate().map_err(|_| 1138u32)?;
        Ok(row)
    })?;
    let (heads, tips) = History::project(heads, |key: Head, raw| {
        let row: HeadRecord = canonical(raw, 961)?;
        row.validate().map_err(|_| 1139u32)?;
        if !needs_binding(key.namespace().protocol_id()) {
            return Ok(row);
        }
        let mut provenance = row.provenance().clone();
        get(key.namespace())?.provenance(&mut provenance)?;
        HeadRecord::new(
            row.epoch(),
            row.root(),
            provenance,
            row.retention_anchor(),
            row.retained_root_count(),
        )
        .map_err(|_| 962)
    })?;
    check_heads(&history.current, &tips.current)?;
    check_heads(&history.rollback(), &tips.rollback())?;
    Ok([commitments, roots, nullifiers, heads])
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_adoption_import::{predecessor::predecessor_id_bytes, retired_literal};
    use iroha_crypto::{Algorithm, KeyPair};
    use iroha_data_model::account::address::ChainDiscriminantGuard;

    #[test]
    fn unaffected_nullifiers_are_checked_in_both_images_without_rewriting() {
        use iroha_data_model::privacy::{
            PrivacyPolicyIdV1, PrivacyStatementDigestV1, PrivacyZkAcePolicyRecordDigestV1,
            PrivacyZkAceReplayNullifierV1,
        };
        use norito::json::JsonKeyCodec as _;
        let policy = PrivacyPolicyIdV1::new([1; 32]);
        let mut key = String::new();
        Nullifier::zk_ace_replay(policy, PrivacyZkAceReplayNullifierV1::new([21; 6]).unwrap())
            .unwrap()
            .encode_json_key(&mut key);
        let row = Item::zk_ace_verified_authorization(
            policy,
            PrivacyZkAcePolicyRecordDigestV1::new([2; 32]),
            PrivacyStatementDigestV1::new([3; 32]),
            1,
            0,
        )
        .unwrap();
        let row = encode(&row).unwrap();
        let table = format!(r#"{{"revert":{{{key}:{{"value":{row}}}}},"blocks":{{{key}:{row}}}}}"#);
        let empty = r#"{"revert":{},"blocks":{}}"#;
        let check = |raw: &str| convert(empty, empty, raw, empty, &Addresses::new());
        assert_eq!(check(&table).unwrap()[2], table);
        let corrupt = table.replacen(r#""admitted_at_height":1"#, r#""admitted_at_height":0"#, 1);
        assert_eq!(check(&corrupt), Err(1131));
    }

    #[test]
    fn shared_orchard_rows_retain_their_own_bootstrap_and_custody_protocol() {
        let _guard = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
        let key = KeyPair::from_seed(vec![31; 32], Algorithm::Ed25519);
        let old = AccountController::Single(key.public_key().clone());
        let new = AccountId::new(key.public_key().clone());
        let literal =
            retired_literal(&predecessor_id_bytes(&old).unwrap(), TAIRA_DISCRIMINANT).unwrap();
        let addresses = Addresses::from([(literal.clone(), new.to_string())]);
        let pool_id = PrivacyPoolIdV1::new([7; 32]);
        let def = AssetDefinitionId::from_uuid_bytes([
            1, 2, 3, 4, 5, 6, 0x40, 8, 0x80, 10, 11, 12, 13, 14, 15, 16,
        ])
        .unwrap();
        let scope = AssetBalanceScope::Global;
        let a = Bootstrap::new(pool_id, def.clone(), scope, new.clone()).unwrap();
        let b = Ironwood::new(pool_id, def.clone(), scope, new.clone()).unwrap();
        let historical_a = LegacyBootstrap {
            pool_id,
            asset_definition_id: def.clone(),
            public_balance_scope: scope,
            reserve_account: old.clone(),
        };
        let historical_b = LegacyIronwood {
            pool_id,
            asset_definition_id: def.clone(),
            public_balance_scope: scope,
            reserve_account: old,
        };
        let domain_a = PRIVACY_ORCHARD_POOL_BOOTSTRAP_DIGEST_DOMAIN_V1;
        let domain_b = PRIVACY_IRONWOOD_POOL_BOOTSTRAP_DIGEST_DOMAIN_V1;
        let prior_a = retired_digest(&historical_a, domain_a).unwrap();
        let prior_b = retired_digest(&historical_b, domain_b).unwrap();
        assert_ne!(prior_a, prior_b);
        // Check both canonical frame names and length-prefixed transcripts
        // against the native digest owners using current account bytes.
        let current_a = a.digest().unwrap();
        let current_b = Digest::new(*b.digest().unwrap().as_bytes());
        assert_eq!(retired_digest(&a, domain_a), Ok(current_a));
        assert_eq!(retired_digest(&b, domain_b), Ok(current_b));
        assert_eq!(
            <LegacyBootstrap as norito::NoritoSchema>::frame_name(),
            <Bootstrap as norito::NoritoSchema>::frame_name()
        );
        assert_eq!(
            <LegacyIronwood as norito::NoritoSchema>::frame_name(),
            <Ironwood as norito::NoritoSchema>::frame_name()
        );
        let asset = AssetId::with_scope(def.clone(), new, scope);
        for (namespace, prior, current, other) in [
            (a.namespace(), prior_a, current_a, prior_b),
            (b.namespace(), prior_b, current_b, prior_a),
        ] {
            let mut state = State {
                bootstrap_digest: prior,
                asset_definition_id: def.clone(),
                public_balance_scope: scope,
                reserve_account: literal.clone(),
                epoch: 1,
                root: PrivacyRootV1::new([1; 32]),
                tree_size: 0,
                leaf: None,
                ommers: vec![],
            };
            let (original_key, binding) = Binding::new(namespace, &state, &addresses).unwrap();
            assert_eq!(binding.prior, prior);
            assert_eq!(binding.current, current);
            assert_ne!(binding.prior, binding.current);
            assert_eq!(
                binding.next,
                Key::public_reserve_custody(namespace.protocol_id(), &asset).unwrap()
            );
            assert_ne!(original_key, binding.next);
            for wrong in [other, current, Digest::new([0; 32])] {
                state.bootstrap_digest = wrong;
                assert!(matches!(
                    Binding::new(namespace, &state, &addresses),
                    Err(936)
                ));
            }
        }
    }
}
