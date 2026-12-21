//! Preserve Orchard and Ironwood pools and all public state as the account wire format
//! changes. Reconstruct both old hash preimages from the reserve's authenticated
//! controller and complete asset identity before deriving either new reference.
//! No historical proof, root or verified statement is recalculated.
use super::super::{TAIRA_DISCRIMINANT, triggers::filters::RetiredAsset};
use super::{Addresses, Checked, LIMIT, canonical, storage};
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
use std::collections::BTreeMap;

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
    storage(commitments, |key: Key, raw| {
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
    let commitments = storage(commitments, |key: Key, raw| {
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
        if let Some(state) = item.orchard_pool_state_ref() {
            state.validate().map_err(|_| 956u32)?;
        }
        Ok((target, Some(value)))
    })?;
    let roots = storage(roots, |key: Root, raw| {
        let link = get(key.namespace())?;
        let Some(raw) = raw else {
            return Ok((key, None));
        };
        let mut row: Provenance = canonical(raw, 957)?;
        link.provenance(&mut row)?;
        Ok((key, Some(encode(&row)?)))
    })?;
    let nullifiers = storage(nullifiers, |key: Nullifier, raw| {
        let Nullifier::OrchardNullifier { namespace, .. } = key else {
            return Err(958);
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
        Ok((key, Some(encode(&row)?)))
    })?;
    let heads = storage(heads, |key: Head, raw| {
        let link = get(key.namespace())?;
        let Some(raw) = raw else {
            return Ok((key, None));
        };
        let row: HeadRecord = canonical(raw, 961)?;
        let mut provenance = row.provenance().clone();
        link.provenance(&mut provenance)?;
        let projected = HeadRecord::new(
            row.epoch(),
            row.root(),
            provenance,
            row.retention_anchor(),
            row.retained_root_count(),
        )
        .map_err(|_| 962u32)?;
        Ok((key, Some(encode(&projected)?)))
    })?;
    Ok([commitments, roots, nullifiers, heads])
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_adoption_import::{predecessor::predecessor_id_bytes, retired_literal};
    use iroha_crypto::{Algorithm, KeyPair};
    use iroha_data_model::account::address::ChainDiscriminantGuard;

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
