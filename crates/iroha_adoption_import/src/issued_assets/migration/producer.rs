//! One-time offline storage producer for a transparent issue and its direct grants.
//!
//! The target stores native keyed rows, never the source projection or its retired
//! identifiers. Read-back reconstructs those identifiers from stored controllers.
//! A caller must authenticate the source, bind the wallet ledger and its permanent
//! reserve registrations, and join the non-monetary account and definition fields
//! separately. This scoped export cannot authorize activation or replace a World.

use super::{
    IssueMigration, MigratedControllerV1, MigratedIssueV1, MigrationRefusal, RetainedControlsV1,
};
use crate::predecessor::predecessor_id_bytes;
use iroha_data_model::{
    account::{AccountController, AccountId},
    asset::{AssetBalancePolicy, AssetBalanceScope, AssetDefinitionId, AssetId, AssetValue},
    permission::{Permission, Permissions},
};
use iroha_primitives::{
    json::Json,
    numeric::{NumericSpec, Quantity},
};
use std::collections::{BTreeMap, BTreeSet};
use thiserror::Error;

const IMAGE_LIMIT: usize = 16 << 20;
const MINT: &str = "CanMintAssetWithDefinition";
const MANAGE: &str = "CanManageKagemushaWallet";

/// The exact monetary columns of the definition. Registration metadata, domain,
/// mintability and confidential policy must come from the authenticated record.
#[derive(Clone, Debug, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_adoption_import::MonetaryDefinitionV1")]
pub struct MonetaryDefinitionV1 {
    /// Current issuer, including an issuer with no balance.
    pub owned_by: AccountId,
    /// Exact original decimal specification.
    pub spec: NumericSpec,
    /// Original concrete-balance partitioning.
    pub balance_scope_policy: AssetBalancePolicy,
    /// Independently retained outstanding quantity.
    pub total_quantity: Quantity,
}

/// A single issue's target tables. The three World maps use Core's actual
/// key and value types. The reserve directory is a custody obligation to
/// reconcile with the wallet ledger, even for an empty reserve bucket.
#[derive(Clone, Debug, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_adoption_import::FinancialStoreV1")]
pub struct FinancialStoreV1 {
    /// Keyed monetary fields for exactly one definition.
    pub definition: (AssetDefinitionId, MonetaryDefinitionV1),
    /// Complete signing controllers, including unfunded authorities.
    pub account_controllers: BTreeMap<AccountId, AccountController>,
    /// Nonzero concrete balances, including their original scopes.
    pub assets: BTreeMap<AssetId, AssetValue>,
    /// Direct grants grouped by grantee, without role-derived permissions.
    pub account_permissions: BTreeMap<AccountId, Permissions>,
    /// Protected, exact asset buckets for this issue.
    pub reserves: BTreeSet<AssetId>,
    /// Obligations to reproduce from the other protected stores.
    pub controls: RetainedControlsV1,
}

/// A refusal deliberately omits all account identifiers and monetary values.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum ProducerError {
    /// Inconsistent balances, controllers or evidence.
    #[error(transparent)]
    Projection(#[from] MigrationRefusal),
    /// The issuer, account bindings, holdings or reserve keys are inconsistent.
    #[error("invalid issued-asset storage rows")]
    Storage,
    /// A direct grant is unexpected, ambiguous, missing or out of scope.
    #[error("invalid issued-asset grant set")]
    Grants,
    /// The registered reserve, historical ownership or reference counts differ.
    #[error("wallet reserve inventory differs")]
    Custody,
    /// Bounded canonical decoding or encoding failed.
    #[error("invalid financial storage image")]
    Encoding,
    /// The reconstructed inventory differs from the independent source.
    #[error("financial storage read-back differs")]
    Readback,
}

/// Inverse projection and strictly ordered direct grants.
pub type Readback = (MigratedIssueV1, Vec<(AccountId, Permission)>);

fn validate_grants(
    issue: &MigratedIssueV1,
    grants: &[(AccountId, Permission)],
) -> Result<(), ProducerError> {
    if grants.is_empty() || grants.windows(2).any(|rows| rows[0] >= rows[1]) {
        return Err(ProducerError::Grants);
    }
    let payload = Json::try_new(BTreeMap::from([("asset_definition", issue.id.clone())]))
        .map_err(|_| ProducerError::Encoding)?;
    let mut pending: BTreeSet<_> = issue
        .accounts
        .iter()
        .filter(|a| a.reserve)
        .map(|a| &a.account)
        .collect();
    for (id, permission) in grants {
        let i = issue
            .accounts
            .binary_search_by(|row| row.account.cmp(id))
            .map_err(|_| ProducerError::Grants)?;
        if permission.payload() != &payload {
            return Err(ProducerError::Grants);
        }
        match permission.name() {
            MINT if !issue.accounts[i].reserve => {}
            MANAGE if pending.remove(id) => {}
            _ => return Err(ProducerError::Grants),
        }
    }
    if !pending.is_empty() {
        return Err(ProducerError::Grants);
    }
    Ok(())
}

/// Materialize a fresh canonical target from an independently authenticated
/// issue and its sorted, exact definition-scoped mint and reserve permissions.
///
/// # Errors
/// Rejects ambiguous mappings, non-conserving supply, invalid grants, oversized
/// images and reserves whose exact bucket cannot be recovered from the source.
pub fn produce(
    issue: &MigratedIssueV1,
    grants: &[(AccountId, Permission)],
) -> Result<Vec<u8>, ProducerError> {
    IssueMigration::from_projection(issue)?;
    validate_grants(issue, grants)?;
    let mut store = FinancialStoreV1 {
        definition: (
            issue.id.clone(),
            MonetaryDefinitionV1 {
                owned_by: issue.owner.clone(),
                spec: issue.spec,
                balance_scope_policy: issue.policy,
                total_quantity: issue.supply.clone(),
            },
        ),
        account_controllers: BTreeMap::new(),
        assets: BTreeMap::new(),
        account_permissions: BTreeMap::new(),
        reserves: BTreeSet::new(),
        controls: issue.controls,
    };
    for row in &issue.accounts {
        if store
            .account_controllers
            .insert(row.account.clone(), row.controller.clone())
            .is_some()
        {
            return Err(ProducerError::Storage);
        }
        if row.reserve {
            // A boolean cannot establish which data space owns a restricted reserve.
            // Never derive the bucket from the current, possibly empty balances.
            if issue.policy != AssetBalancePolicy::Global
                || !store
                    .reserves
                    .insert(AssetId::new(issue.id.clone(), row.account.clone()))
            {
                return Err(ProducerError::Storage);
            }
        }
    }
    for (key, value) in &issue.holdings {
        if store
            .assets
            .insert(key.clone(), AssetValue::new(value.clone()))
            .is_some()
        {
            return Err(ProducerError::Storage);
        }
    }
    for (grantee, permission) in grants {
        if !store
            .account_permissions
            .entry(grantee.clone())
            .or_default()
            .insert(permission.clone())
        {
            return Err(ProducerError::Grants);
        }
    }
    let bytes = norito::encode_canonical(&store).map_err(|_| ProducerError::Encoding)?;
    verify_readback(issue, grants, &bytes)?;
    Ok(bytes)
}

/// Recover an inventory from storage alone. The source is unavailable to this
/// function. It derives the historical account bytes, totals each balance once
/// and expands the actual stored permission sets.
///
/// # Errors
/// Refuses noncanonical maps and any orphaned key, wrong scope, unbound
/// controller, invalid permission, inconsistent control or supply mismatch.
pub fn readback(bytes: &[u8]) -> Result<Readback, ProducerError> {
    if bytes.is_empty() || bytes.len() > IMAGE_LIMIT {
        return Err(ProducerError::Encoding);
    }
    let store: FinancialStoreV1 =
        norito::decode_canonical_with_limits(bytes, norito::canonical_decode_limits(bytes.len()))
            .map_err(|_| ProducerError::Encoding)?;
    if norito::encode_canonical(&store).map_err(|_| ProducerError::Encoding)? != bytes {
        return Err(ProducerError::Encoding);
    }
    let (id, d) = store.definition;
    if !store.account_controllers.contains_key(&d.owned_by) {
        return Err(ProducerError::Storage);
    }
    let mut protected = BTreeSet::new();
    for key in store.reserves {
        if key.definition() != &id
            || d.balance_scope_policy != AssetBalancePolicy::Global
            || *key.scope() != AssetBalanceScope::Global
            || !store.account_controllers.contains_key(key.account())
            || !protected.insert(key.account().clone())
        {
            return Err(ProducerError::Storage);
        }
    }
    let mut total = Quantity::zero();
    let mut holdings = Vec::with_capacity(store.assets.len());
    for (key, value) in store.assets {
        let amount = value.into_inner();
        if key.definition() != &id
            || !store.account_controllers.contains_key(key.account())
            || amount.is_zero()
            || d.spec.check(amount.as_numeric()).is_err()
        {
            return Err(ProducerError::Storage);
        }
        total = total
            .checked_add(&amount)
            .map_err(|_| ProducerError::Storage)?;
        holdings.push((key, amount));
    }
    if total != d.total_quantity {
        return Err(ProducerError::Storage);
    }
    let mut accounts = Vec::with_capacity(store.account_controllers.len());
    for (account, controller) in store.account_controllers {
        if !account.is_bound_to(&controller) {
            return Err(ProducerError::Storage);
        }
        accounts.push(MigratedControllerV1 {
            retired: predecessor_id_bytes(&controller).map_err(|_| ProducerError::Storage)?,
            reserve: protected.contains(&account),
            account,
            controller,
        });
    }
    let issue = MigratedIssueV1 {
        id,
        owner: d.owned_by,
        spec: d.spec,
        policy: d.balance_scope_policy,
        supply: d.total_quantity,
        accounts,
        holdings,
        controls: store.controls,
    };
    IssueMigration::from_projection(&issue)?;
    let mut grants = Vec::new();
    for (id, permissions) in store.account_permissions {
        if permissions.is_empty() {
            return Err(ProducerError::Grants);
        }
        grants.extend(
            permissions
                .into_iter()
                .map(|permission| (id.clone(), permission)),
        );
    }
    validate_grants(&issue, &grants)?;
    Ok((issue, grants))
}

/// Compare a separately exported target with the original authenticated issue
/// and direct grants. Calling this after persistence detects storage changes.
///
/// # Errors
/// Refuses invalid storage and every source mismatch, including compensating
/// balance changes, lost zero-balance authorities and altered direct grants.
pub fn verify_readback(
    issue: &MigratedIssueV1,
    grants: &[(AccountId, Permission)],
    bytes: &[u8],
) -> Result<(), ProducerError> {
    let (recovered, permissions) = readback(bytes)?;
    if &recovered != issue || permissions != grants {
        return Err(ProducerError::Readback);
    }
    Ok(())
}

pub use custody::{reserve_rows, verify_reserve_rows};

mod custody {
    use super::*;
    use iroha_crypto::Hash;
    use iroha_data_model::kagemusha::{
        KagemushaWalletAssetScopeV1 as AssetScope, KagemushaWalletDigestRoleV1,
        KagemushaWalletLedgerKeyV1 as Key, KagemushaWalletSchemeV1 as Scheme,
        kagemusha_wallet_account_digest_v1, kagemusha_wallet_digest_v1,
    };
    use iroha_primitives::numeric::MAX_DECIMAL_SCALE;

    type Rows = BTreeMap<Key, Vec<u8>>;
    type Result<T> = std::result::Result<T, ProducerError>;
    const REFUSAL: ProducerError = ProducerError::Custody;
    // iroha_core::kagemusha_wallet_v1::storage permanent custody tables.
    const REGISTRATION: u8 = 1;
    const RESERVE: u8 = 9;
    const ACCOUNT: u8 = 10;
    const DEFINITION: u8 = 11;

    // The predecessor's AccountId forwarded its entire bare payload to
    // AccountController. Only a root account frame adds the AccountId schema.
    // This one-time reader is never used to decode a current account.
    #[derive(norito::NoritoSchema)]
    #[norito_schema(name = "iroha_data_model::account::model::AccountId")]
    struct EmbeddedAccount(AccountController);

    impl norito::SerializePayload for EmbeddedAccount {
        fn serialize(
            &self,
            writer: &mut norito::core::Encoder<'_>,
        ) -> std::result::Result<(), norito::Error> {
            norito::SerializePayload::serialize(&self.0, writer)
        }
    }

    #[derive(norito::Encode, norito::NoritoSchema)]
    #[norito_schema(name = "iroha_data_model::asset::id::model::AssetId")]
    struct EmbeddedBucket {
        account: AccountController,
        definition: AssetDefinitionId,
        scope: AssetBalanceScope,
    }

    #[derive(Clone, norito::Encode, norito::Decode, norito::NoritoSchema)]
    #[norito_schema(name = "iroha_core::kagemusha_wallet_v1::Registration")]
    struct EmbeddedRegistration {
        scheme: Scheme,
        asset: AssetScope,
        reserve: AccountController,
        balance_scope: AssetBalanceScope,
    }

    #[derive(Clone, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema)]
    #[norito_schema(name = "iroha_core::kagemusha_wallet_v1::Registration")]
    struct Registration {
        scheme: Scheme,
        asset: AssetScope,
        reserve: AccountId,
        balance_scope: AssetBalanceScope,
    }

    // Preserve Core's field types exactly. Norito derives encode a literal
    // byte array as packed bytes, whereas the stored Digest alias retains
    // each element's framing. Both historical and current owners use Digest.
    type Digest = [u8; 32];

    #[derive(norito::Encode, norito::NoritoSchema)]
    #[norito_schema(name = "iroha_core::kagemusha_wallet_v1::ReserveOwner")]
    struct Owner {
        scheme: Digest,
        asset: Digest,
    }

    fn encode<T: norito::NoritoSerialize>(record: &T) -> Result<Vec<u8>> {
        norito::encode_canonical(record).map_err(|_| ProducerError::Encoding)
    }

    fn decode<T>(bytes: &[u8]) -> Result<T>
    where
        T: norito::NoritoSerialize,
        for<'de> T: norito::NoritoDeserialize<'de>,
    {
        if bytes.is_empty() || bytes.len() > IMAGE_LIMIT {
            return Err(ProducerError::Encoding);
        }
        let record: T = norito::decode_canonical_with_limits(
            bytes,
            norito::canonical_decode_limits(bytes.len()),
        )
        .map_err(|_| ProducerError::Encoding)?;
        if encode(&record)? != bytes {
            return Err(ProducerError::Encoding);
        }
        Ok(record)
    }

    #[derive(Default)]
    struct Index {
        owners: Rows,
        references: BTreeMap<Key, u64>,
    }

    impl Index {
        // Reproduce Core's complete-frame digests and count every registration,
        // across schemes and assets, before selecting the requested issue.
        fn record(
            &mut self,
            key: Key,
            definition: &AssetDefinitionId,
            account: [u8; 32],
            bucket: &[u8],
        ) -> Result<()> {
            let (_, scheme, asset, _) = key.components();
            let namespace = *Hash::new(b"iroha:kagemusha:ledger-custody-index:v1\0").as_ref();
            let owner = Hash::new_from_chunks(&[b"iroha:kagemusha:reserve-asset:v1\0", bucket]);
            let key = Key::from_parts(RESERVE, namespace, *owner.as_ref(), [0; 32]);
            if self
                .owners
                .insert(key, encode(&Owner { scheme, asset })?)
                .is_some()
            {
                return Err(REFUSAL);
            }
            let def = Hash::new_from_chunks(&[
                b"iroha:kagemusha:reserve-definition:v1\0",
                &encode(definition)?,
            ]);
            for (tag, digest) in [(ACCOUNT, account), (DEFINITION, *def.as_ref())] {
                let count = self
                    .references
                    .entry(Key::from_parts(tag, namespace, digest, [0; 32]))
                    .or_default();
                *count = count.checked_add(1).ok_or(REFUSAL)?;
            }
            Ok(())
        }

        fn current(&mut self, key: Key, row: &Registration) -> Result<()> {
            let bucket = AssetId::with_scope(
                row.asset.asset.clone(),
                row.reserve.clone(),
                row.balance_scope,
            );
            self.record(
                key,
                &row.asset.asset,
                kagemusha_wallet_account_digest_v1(&row.reserve).map_err(|_| REFUSAL)?,
                &encode(&bucket)?,
            )
        }

        fn rows(mut self) -> Result<Rows> {
            for (key, n) in self.references {
                self.owners.insert(key, encode(&n)?);
            }
            Ok(self.owners)
        }

        fn verify(self, rows: &Rows) -> Result<()> {
            let expected = self.rows()?;
            let actual = rows
                .iter()
                .filter(|(key, _)| matches!(key.components().0, RESERVE | ACCOUNT | DEFINITION));
            if !actual.eq(expected.iter()) {
                return Err(REFUSAL);
            }
            Ok(())
        }
    }

    fn registrations(
        issue: &MigratedIssueV1,
        wallet: &Rows,
        network: [u8; 32],
    ) -> Result<BTreeMap<Key, Registration>> {
        IssueMigration::from_projection(issue)?;
        if wallet.len() as u64 != issue.controls.wallet_count {
            return Err(REFUSAL);
        }
        let mut protected: BTreeMap<_, _> = issue
            .accounts
            .iter()
            .filter(|a| a.reserve)
            .map(|a| (a.account.clone(), &a.controller))
            .collect();
        let mut index = Index::default();
        let mut result = BTreeMap::new();
        let mut incarnation = None;
        for (&key, value) in wallet {
            let (tag, scheme, asset, entry) = key.components();
            if tag != REGISTRATION {
                continue;
            }
            let r: EmbeddedRegistration = decode(value)?;
            r.scheme.validate().map_err(|_| REFUSAL)?;
            r.asset.validate().map_err(|_| REFUSAL)?;
            if r.scheme.network_id != network
                || r.scheme.scheme_id() != scheme
                || r.asset.asset_digest() != asset
                || entry != [0; 32]
            {
                return Err(REFUSAL);
            }
            let account = kagemusha_wallet_digest_v1(
                KagemushaWalletDigestRoleV1::Account,
                &encode(&EmbeddedAccount(r.reserve.clone()))?,
            );
            let bucket = EmbeddedBucket {
                account: r.reserve.clone(),
                definition: r.asset.asset.clone(),
                scope: r.balance_scope,
            };
            index.record(key, &r.asset.asset, account, &encode(&bucket)?)?;
            let id = r.reserve.account_id().map_err(|_| REFUSAL)?;
            if r.asset.asset != issue.id {
                // A shared account reference cannot be installed from an
                // issue-local export if it is also used by another definition.
                if issue.accounts.iter().any(|a| a.reserve && a.account == id) {
                    return Err(REFUSAL);
                }
                continue;
            }
            if issue.policy != AssetBalancePolicy::Global
                || r.balance_scope != AssetBalanceScope::Global
                || issue.spec.scale().unwrap_or(MAX_DECIMAL_SCALE) != r.asset.scale
                || protected.remove(&id) != Some(&r.reserve)
                || incarnation
                    .replace(r.asset.asset_incarnation)
                    .is_some_and(|v| v != r.asset.asset_incarnation)
            {
                return Err(REFUSAL);
            }
            result.insert(
                key,
                Registration {
                    scheme: r.scheme,
                    asset: r.asset,
                    reserve: id,
                    balance_scope: r.balance_scope,
                },
            );
        }
        index.verify(wallet)?;
        if !protected.is_empty() {
            return Err(REFUSAL);
        }
        Ok(result)
    }

    /// Re-key this issue's permanent registration, owner and reference rows.
    /// The caller must authenticate the complete original ledger preimage against
    /// the issue's wallet digest and reject duplicate or unordered keys before
    /// constructing the map. The network is from the authenticated genesis.
    /// Other wallet rows (including verifier, issuance and spent-state records)
    /// are separate mandatory migration inputs. No missing row is synthesized.
    ///
    /// # Errors
    /// Refuses changed registration identities, unknown reserves, ambiguous
    /// scope, shared cross-issue reserve accounts or inconsistent indexes.
    pub fn reserve_rows(
        issue: &MigratedIssueV1,
        wallet: &BTreeMap<Key, Vec<u8>>,
        network: [u8; 32],
    ) -> std::result::Result<BTreeMap<Key, Vec<u8>>, ProducerError> {
        let mut index = Index::default();
        let mut target = Rows::new();
        for (key, row) in registrations(issue, wallet, network)? {
            index.current(key, &row)?;
            target.insert(key, encode(&row)?);
        }
        target.extend(index.rows()?);
        verify_reserve_rows(issue, wallet, network, &target)?;
        Ok(target)
    }

    /// Independently read the selected target custody rows and verify all links
    /// back to the complete authenticated original ledger used by [reserve_rows].
    ///
    /// # Errors
    /// Refuses any absent or additional registration, changed asset incarnation,
    /// scheme, controller or scope, and any missing, stale or extra index entry.
    pub fn verify_reserve_rows(
        issue: &MigratedIssueV1,
        wallet: &BTreeMap<Key, Vec<u8>>,
        network: [u8; 32],
        target: &BTreeMap<Key, Vec<u8>>,
    ) -> std::result::Result<(), ProducerError> {
        let mut pending = registrations(issue, wallet, network)?;
        let mut index = Index::default();
        for (&key, value) in target {
            match key.components().0 {
                REGISTRATION => {
                    let row: Registration = decode(value)?;
                    if pending.remove(&key).as_ref() != Some(&row) {
                        return Err(REFUSAL);
                    }
                    index.current(key, &row)?;
                }
                RESERVE | ACCOUNT | DEFINITION => {}
                _ => return Err(REFUSAL),
            }
        }
        if !pending.is_empty() {
            return Err(REFUSAL);
        }
        index.verify(target)
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use iroha_data_model::kagemusha::{
            KagemushaDevicePublicKeyV1, kagemusha_wallet_provider_contract_v1,
        };

        #[test]
        fn original_owner_uses_the_complete_core_digest_frame() {
            use sha2::{Digest as _, Sha256};

            // A fixed public test vector, independent of Index::record.
            let bytes = encode(&Owner {
                scheme: [1; 32],
                asset: [2; 32],
            })
            .unwrap();
            assert_eq!(bytes.len(), 170);
            assert_eq!(
                hex::encode(Sha256::digest(&bytes)),
                "246ea57692acf7eba1f3294ebf477df9a6c8ee2f2f0893c341f100b7018b0398"
            );
        }

        fn sample() -> (MigratedIssueV1, Rows, Key) {
            let (mut issue, _) = super::super::tests::example();
            let reserve = issue.accounts.iter().find(|a| a.reserve).unwrap();
            // Uncompressed P-256 standard base point. The test has no signing operations.
            let point = hex::decode(concat!(
                "04",
                "6b17d1f2e12c4247f8bce6e563a440f277037d812deb33a0f4a13945d898c296",
                "4fe342e2fe1a7f9b8ee7eb4a7c0f9e162bce33576b315ececbb6406837bf51f5"
            ))
            .unwrap();
            let scheme = Scheme {
                version: 1,
                network_id: [11; 32],
                scheme_root_key: KagemushaDevicePublicKeyV1::from_sec1_bytes(&point).unwrap(),
                relation_id: [1; 32],
                provider_contract: kagemusha_wallet_provider_contract_v1(),
            };
            let asset = AssetScope {
                version: 1,
                asset: issue.id.clone(),
                asset_incarnation: [13; 32],
                scale: 2,
            };
            let r = EmbeddedRegistration {
                scheme,
                asset: asset.clone(),
                reserve: reserve.controller.clone(),
                balance_scope: AssetBalanceScope::Global,
            };
            let key = Key::from_parts(
                REGISTRATION,
                scheme.scheme_id(),
                asset.asset_digest(),
                [0; 32],
            );
            let bucket = EmbeddedBucket {
                account: r.reserve.clone(),
                definition: issue.id.clone(),
                scope: r.balance_scope,
            };
            let mut index = Index::default();
            let account = kagemusha_wallet_digest_v1(
                KagemushaWalletDigestRoleV1::Account,
                &encode(&EmbeddedAccount(r.reserve.clone())).unwrap(),
            );
            index
                .record(key, &issue.id, account, &encode(&bucket).unwrap())
                .unwrap();
            let mut rows = index.rows().unwrap();
            rows.insert(key, encode(&r).unwrap());
            issue.controls.wallet_count = rows.len() as u64;
            (issue, rows, key)
        }

        #[test]
        fn owner_and_reference_rows_are_rekeyed_from_the_registration() {
            let (issue, original, key) = sample();
            let current = reserve_rows(&issue, &original, [11; 32]).unwrap();
            assert_eq!(current.len(), 4);
            assert_ne!(current[&key], original[&key]);
            let r: Registration = decode(&current[&key]).unwrap();
            assert_eq!(
                r.reserve,
                issue.accounts.iter().find(|a| a.reserve).unwrap().account
            );
            let bucket = AssetId::new(issue.id.clone(), r.reserve.clone());
            let digest = *Hash::new_from_chunks(&[
                b"iroha:kagemusha:reserve-asset:v1\0",
                &norito::to_bytes(&bucket).unwrap(),
            ])
            .as_ref();
            let namespace = *Hash::new(b"iroha:kagemusha:ledger-custody-index:v1\0").as_ref();
            let owner = Key::from_parts(RESERVE, namespace, digest, [0; 32]);
            let account = Key::from_parts(
                ACCOUNT,
                namespace,
                kagemusha_wallet_account_digest_v1(&r.reserve).unwrap(),
                [0; 32],
            );
            assert!(!original.contains_key(&owner) && !original.contains_key(&account));
            assert_eq!(
                current[&owner],
                encode(&Owner {
                    scheme: r.scheme.scheme_id(),
                    asset: r.asset.asset_digest()
                })
                .unwrap()
            );
            assert_eq!(current[&account], encode(&1_u64).unwrap());
            let definition = original
                .keys()
                .find(|key| key.components().0 == DEFINITION)
                .unwrap();
            assert_eq!(current[definition], original[definition]);
            verify_reserve_rows(&issue, &original, [11; 32], &current).unwrap();
            assert!(verify_reserve_rows(&issue, &original, [11; 32], &original).is_err());
        }

        #[test]
        fn custody_join_rejects_stale_missing_extra_or_redirected_rows() {
            let (issue, original, key) = sample();
            let current = reserve_rows(&issue, &original, [11; 32]).unwrap();
            assert!(reserve_rows(&issue, &original, [9; 32]).is_err());
            for (&k, _) in &original {
                let mut changed = original.clone();
                changed.remove(&k);
                let mut adjusted = issue.clone();
                adjusted.controls.wallet_count -= 1;
                assert!(reserve_rows(&adjusted, &changed, [11; 32]).is_err());
                let mut changed = original.clone();
                *changed.get_mut(&k).unwrap() = encode(&2_u64).unwrap();
                assert!(reserve_rows(&issue, &changed, [11; 32]).is_err());
            }
            for k in current.keys() {
                let mut changed = current.clone();
                changed.remove(k);
                assert!(verify_reserve_rows(&issue, &original, [11; 32], &changed).is_err());
            }
            let mut changed = current.clone();
            changed.insert(
                Key::from_parts(ACCOUNT, [7; 32], [7; 32], [0; 32]),
                encode(&1_u64).unwrap(),
            );
            assert!(verify_reserve_rows(&issue, &original, [11; 32], &changed).is_err());
            let mut changed = current;
            let mut target: Registration = decode(&changed[&key]).unwrap();
            target.reserve = issue.owner.clone();
            changed.insert(key, encode(&target).unwrap());
            assert!(verify_reserve_rows(&issue, &original, [11; 32], &changed).is_err());
        }
    }
}

#[cfg(test)]
mod tests;
