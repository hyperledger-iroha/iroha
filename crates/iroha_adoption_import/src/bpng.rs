//! Offline preservation check for the BPNG deployment on the original Taira chain.
//!
//! The predecessor reader must first verify the complete World against its certified
//! block. Supply that independently approved anchor, the signed runtime's authority
//! aliases and the registered scheme/asset key. Read the installed projection back
//! from its own World, before any post-cut transaction. Never populate it from the
//! planned writes. A successful comparison does not authenticate a snapshot or
//! prove the rest of the World, service databases or access to signing devices.
//!
//! KAGEMUSHA records include signed originals, historical credentials and permanent
//! replay indexes. Compare their exact bytes under the original keys. A release
//! changing that layout needs separate authorization and evidence.
//!
//! For the two retained recovery cuts use [`PublishedTairaCut::stage_bpng_recovery`].
//! Both generic entry points also enforce the signed authority and wallet pins
//! at those cuts. Neither the counts nor the pins authenticate a caller's World.

use std::collections::{BTreeMap, BTreeSet};

use iroha_data_model::{
    account::{AccountController, AccountIdBytes},
    asset::{AssetBalancePolicy, AssetBalanceScope, AssetDefinitionId},
    kagemusha::KagemushaWalletLedgerKeyV1,
    sumeragi_finality::pq::{TAIRA_CHAIN_ID_V1, TAIRA_NETWORK_ID_V1},
};
use iroha_primitives::numeric::Quantity;
use sha2::{Digest as _, Sha256};
use thiserror::Error;

use crate::{AccountTable, decode_retired_literal, rekey_controller_id, retired_controller};

mod import;
mod recovery;
pub use import::{BpngImport, PublishedTairaCut};
pub use recovery::verify_immutable_wallet_records;

// Public identities of the 2026-10-22 Taira deployment, independent of either snapshot.
const PREFIX: u16 = 369;
const KINA: &str = "5HFTUK41MFWnFdeHo5XySHC7PQun";
const REGISTRATION: &str = "d63110f8abb7780997da9a71067b2accee56052e25b334e13b9f365155b7aa87";
const DATASPACE: u64 = 8_648_377_547_929_788_715;
const SCALE: u32 = 2;
const AUTHORITY_ALIASES: [&str; 19] = [
    "sponsor@bpng",
    "banking@bpng",
    "issuance@bpng",
    "treasury1@bpng",
    "treasury2@bpng",
    "treasury3@bpng",
    "admin1@bpng",
    "mint-signer1@bpng",
    "admin2@bpng",
    "admin3@bpng",
    "runtime@bpng",
    "operator@bpng",
    "kagemusha-reserve-20261022@bpng",
    "cbdc@mibank.bpng",
    "admin1@mibank.bpng",
    "admin2@mibank.bpng",
    "admin3@mibank.bpng",
    "operator@mibank.bpng",
    "enrollment@mibank.bpng",
];

/// Independently authorized predecessor cut. The installed World may have a
/// different root, but its adoption record must bind this exact predecessor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TairaCheckpoint {
    /// Original chain identifier.
    pub chain_id: String,
    /// Genesis block hash.
    pub network: [u8; 32],
    /// Last committed block before conversion.
    pub height: u64,
    /// Certified block hash at `height`.
    pub block_hash: [u8; 32],
    /// Certified predecessor World root.
    pub world_root: [u8; 32],
}

/// The asset definition, its provenance and the resolved routing entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KinaRoute {
    /// On-chain definition ID.
    pub definition: AssetDefinitionId,
    /// Registered asset alias.
    pub alias: String,
    /// Register transaction hash.
    pub registration: [u8; 32],
    /// Owning data space.
    pub dataspace: u64,
    /// Resolved physical lane.
    pub lane: u32,
    /// Decimal places permitted by the asset specification.
    pub scale: u32,
    /// Partition rule on the definition.
    pub policy: AssetBalancePolicy,
}

/// Complete projection from one reader. Retain input rows separately so duplicate
/// keys cannot silently overwrite each other. The predecessor uses canonical
/// account bytes, the installed state uses commitment IDs.
#[derive(Clone)]
pub struct BpngState<A> {
    /// Source checkpoint authenticated by this reader.
    pub predecessor: TairaCheckpoint,
    /// Digital Kina definition and routing.
    pub route: KinaRoute,
    /// Definition owner.
    pub owner: A,
    /// Definition's total quantity, read independently of holdings.
    pub supply: Quantity,
    /// Every Digital Kina bucket with its original definition, owner, scope and quantity.
    pub balances: Vec<(AssetDefinitionId, A, AssetBalanceScope, Quantity)>,
    /// Every BPNG and MiBank alias binding, including those without a balance.
    pub aliases: Vec<(String, A)>,
    /// Entire KAGEMUSHA ledger table, including immutable objects and replay indexes.
    pub wallet: Vec<(KagemushaWalletLedgerKeyV1, Vec<u8>)>,
}

/// A preservation failure. Do not include wallet values or identities in diagnostics.
#[derive(Debug, Clone, Copy, Error, PartialEq, Eq)]
pub enum BpngError {
    /// The projection does not belong to the selected Taira cut.
    #[error("Taira predecessor checkpoint differs or is incomplete")]
    Checkpoint,
    /// The deployment, denomination or partition changed.
    #[error("Digital Kina definition, registration or routing differs")]
    Definition,
    /// Refuse unknown or derived subjects without proof of their custody.
    #[error("BPNG controller or account mapping missing or changed")]
    Controller,
    /// A required authority is absent, reassigned or duplicated.
    #[error("BPNG authority pins or alias bindings differ")]
    Authority,
    /// A bucket is malformed, duplicated, missing, added or reassigned.
    #[error("Digital Kina balances differ or are invalid")]
    Balance,
    /// The total is not representable or differs from the holdings.
    #[error("Digital Kina supply differs or overflows")]
    Supply,
    /// Wallet records or the expected registration key are missing or changed.
    #[error("KAGEMUSHA register, ledger originals or replay indexes differ")]
    Wallet,
}

/// Expected semantic inventory. No imported row may supply its own expected value.
pub struct BpngCheckpoint {
    anchor: TairaCheckpoint,
    owner: AccountIdBytes,
    controllers: BTreeMap<AccountIdBytes, AccountController>,
    balances: BTreeMap<AccountIdBytes, Quantity>,
    aliases: BTreeMap<String, AccountIdBytes>,
    wallet: BTreeMap<KagemushaWalletLedgerKeyV1, [u8; 32]>,
}

fn authority_pins<'a>(
    authorities: &[(&'a str, &str)],
) -> Result<BTreeMap<&'a str, Vec<u8>>, BpngError> {
    let mut pins = BTreeMap::new();
    for &(alias, literal) in authorities {
        let retired = decode_retired_literal(literal, PREFIX).map_err(|_| BpngError::Authority)?;
        if pins.insert(alias, retired).is_some() {
            return Err(BpngError::Authority);
        }
    }
    if !AUTHORITY_ALIASES
        .iter()
        .all(|alias| pins.contains_key(alias))
        || pins.len() != AUTHORITY_ALIASES.len()
        || pins.values().collect::<BTreeSet<_>>().len() != 15
    {
        return Err(BpngError::Authority);
    }
    Ok(pins)
}

fn check_route(route: &KinaRoute) -> Result<(), BpngError> {
    if route.definition.canonical_address() != KINA
        || route.alias != "kina#bpng"
        || hex::encode(route.registration) != REGISTRATION
        || route.dataspace != DATASPACE
        || route.lane != 5
        || route.scale != SCALE
        || route.policy != AssetBalancePolicy::Global
    {
        return Err(BpngError::Definition);
    }
    Ok(())
}

/// Preflight a separately authenticated runtime's public route and authority
/// controllers. This checks only the supplied pins, before reading either World.
/// The returned count is the number of distinct commitment IDs.
///
/// # Errors
/// Reject a foreign network, route or alias set, invalid controllers and collisions.
pub fn check_runtime_pins(
    chain: &str,
    network: [u8; 32],
    prefix: u16,
    route: &KinaRoute,
    authorities: &[(&str, &str)],
) -> Result<usize, BpngError> {
    if chain != TAIRA_CHAIN_ID_V1 || network != TAIRA_NETWORK_ID_V1 || prefix != PREFIX {
        return Err(BpngError::Checkpoint);
    }
    check_route(route)?;
    let pins = authority_pins(authorities)?;
    let accounts = crate::AdoptionRekey::new()
        .account_table(pins.into_values(), PREFIX)
        .map_err(|_| BpngError::Controller)?;
    Ok(accounts.rows().len())
}

impl BpngCheckpoint {
    /// Bind the donor inventory to its independent checkpoint and public manifest.
    /// Supply each signed authority alias and its predecessor I105 literal exactly
    /// once. The wallet registration key comes from the verified reserve installation.
    ///
    /// # Errors
    ///
    /// Rejects a foreign cut, an incomplete manifest, any unproved account or
    /// duplicate key, invalid precision, supply drift or absent wallet registration.
    /// At the retained recovery cuts the projection must also match the original
    /// public bindings, coverage and complete wallet inventory.
    pub fn prepare(
        anchor: &TairaCheckpoint,
        accounts: &AccountTable,
        authorities: &[(&str, &str)],
        registration: KagemushaWalletLedgerKeyV1,
        source: BpngState<Vec<u8>>,
    ) -> Result<Self, BpngError> {
        Self::validate(anchor, accounts, authorities, registration, &source)
    }

    fn validate(
        anchor: &TairaCheckpoint,
        accounts: &AccountTable,
        authorities: &[(&str, &str)],
        registration: KagemushaWalletLedgerKeyV1,
        source: &BpngState<Vec<u8>>,
    ) -> Result<Self, BpngError> {
        anchor.check_identity()?;
        let mut pins = authority_pins(authorities)?;
        let recovery_cut = recovery::selected(anchor)?;
        if recovery_cut {
            recovery::check(authorities, registration, source)?;
        }
        for (alias, retired) in &source.aliases {
            if pins
                .remove(alias.as_str())
                .is_some_and(|expected| &expected != retired)
            {
                return Err(BpngError::Authority);
            }
        }
        if !pins.is_empty() {
            return Err(BpngError::Authority);
        }
        let mut controllers = BTreeMap::new();
        let mut expected = Self::read(anchor, source, |retired| {
            let id = accounts
                .new_id(retired)
                .map_err(|_| BpngError::Controller)?;
            // A protocol owner needs its own custody proof. Do not leave it with a
            // fabricated signing controller, even if the old key parses.
            if rekey_controller_id(retired).map_err(|_| BpngError::Controller)? != id {
                return Err(BpngError::Controller);
            }
            let controller = retired_controller(retired).map_err(|_| BpngError::Controller)?;
            controllers.insert(id, controller);
            Ok(id)
        })?;
        if recovery_cut {
            recovery::check_accounts(source)?;
        }
        expected.controllers = controllers;
        let (kind, scheme, asset, entry) = registration.components();
        if kind != 1
            || scheme == [0; 32]
            || asset == [0; 32]
            || entry != [0; 32]
            || !expected.wallet.contains_key(&registration)
        {
            return Err(BpngError::Wallet);
        }
        Ok(expected)
    }

    /// Compare an independent read-back of the converted state. Supply the exact
    /// controller table for the projected owners, holders and aliases.
    ///
    /// # Errors
    ///
    /// Any mismatch blocks adoption, including offsetting changes to two balances.
    pub fn reconcile(
        &self,
        installed: BpngState<AccountIdBytes>,
        controllers: &BTreeMap<AccountIdBytes, AccountController>,
    ) -> Result<(), BpngError> {
        let observed = Self::read(&self.anchor, &installed, |id| Ok(*id))?;
        if &self.controllers != controllers || self.owner != observed.owner {
            return Err(BpngError::Controller);
        }
        if self.aliases != observed.aliases {
            return Err(BpngError::Authority);
        }
        if self.balances != observed.balances {
            return Err(BpngError::Balance);
        }
        if self.wallet != observed.wallet {
            return Err(BpngError::Wallet);
        }
        Ok(())
    }

    fn read<A>(
        anchor: &TairaCheckpoint,
        state: &BpngState<A>,
        mut resolve: impl FnMut(&A) -> Result<AccountIdBytes, BpngError>,
    ) -> Result<Self, BpngError> {
        if &state.predecessor != anchor {
            return Err(BpngError::Checkpoint);
        }
        let route = &state.route;
        check_route(route)?;
        let owner = resolve(&state.owner)?;
        let mut aliases = BTreeMap::new();
        for (alias, subject) in &state.aliases {
            if alias.is_empty() || aliases.insert(alias.clone(), resolve(subject)?).is_some() {
                return Err(BpngError::Authority);
            }
        }
        let mut balances = BTreeMap::new();
        let mut total = Quantity::zero();
        for (definition, holder, scope, amount) in &state.balances {
            if definition != &route.definition
                || *scope != AssetBalanceScope::Global
                || amount.is_zero()
                || amount.scale() > SCALE
            {
                return Err(BpngError::Balance);
            }
            total = total.checked_add(amount).map_err(|_| BpngError::Supply)?;
            if balances.insert(resolve(holder)?, amount.clone()).is_some() {
                return Err(BpngError::Balance);
            }
        }
        if total.is_zero() || total != state.supply {
            return Err(BpngError::Supply);
        }
        let mut wallet = BTreeMap::new();
        for (key, value) in &state.wallet {
            if value.is_empty() || wallet.insert(*key, Sha256::digest(value).into()).is_some() {
                return Err(BpngError::Wallet);
            }
        }
        Ok(Self {
            anchor: state.predecessor.clone(),
            owner,
            controllers: BTreeMap::new(),
            balances,
            aliases,
            wallet,
        })
    }
}

#[cfg(test)]
mod tests;
