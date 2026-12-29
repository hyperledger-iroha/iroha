//! Reconcile the complete authenticated wallet ledger with a single issue
//! projection. Rekey custody and account references, keep claim keys and
//! signed transcripts immutable, and add one opening per historical Load.

use super::{super::Wallet, TAIRA_DISCRIMINANT};
use iroha_adoption_import::{
    predecessor::predecessor_id_bytes, retained_history::RetainedHistory, retired_literal,
};
use iroha_core::{
    kagemusha_wallet_v1::{
        Issuance, KagemushaLoadEventPathV1, LoadCharge, LoadCommand, Registration, WalletRecord,
        stage_adopted_load, validate_row,
    },
    state::taira_successor::encoding,
};
use iroha_crypto::Hash;
use iroha_data_model::{
    account::{AccountClass, AccountController, AccountId, address::ChainDiscriminantGuard},
    asset::{AssetBalanceScope, AssetDefinitionId, AssetId},
    isi::kagemusha_wallet::KagemushaWalletLoadReceiptV1,
    kagemusha::{
        KagemushaWalletAssetScopeV1, KagemushaWalletChargeQuoteV1, KagemushaWalletDigestRoleV1,
        KagemushaWalletLedgerKeyV1 as Key, KagemushaWalletPayoutRecordV1, KagemushaWalletSchemeV1,
        KagemushaWalletSignerCertificateV1, kagemusha_wallet_account_digest_v1,
        kagemusha_wallet_digest_v1,
    },
    sumeragi_finality::pq::TAIRA_NETWORK_ID_V1,
};
use std::collections::{BTreeMap, BTreeSet};

type Checked<T> = Result<T, u32>;
type Digest = [u8; 32];
const REGISTRATION: u8 = 1;
const WALLET: u8 = 2;
const ISSUANCE: u8 = 3;
const UNLOAD: u8 = 4;
const FEE: u8 = 5;
const CERTIFICATE: u8 = 6;
const OWNER: u8 = 9;
const ACCOUNT: u8 = 10;
const DEFINITION: u8 = 11;
const INSTALLATION: u8 = 14;
const EVENT_PATH: u8 = 15;
const ADOPTED_OPENING: u8 = 23;

// Match the predecessor's canonical frames, including the transparent
// account payload and the root schema used by each custody key.
#[derive(norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::kagemusha_wallet_v1::Registration")]
struct Original {
    scheme: KagemushaWalletSchemeV1,
    asset: KagemushaWalletAssetScopeV1,
    reserve: AccountController,
    balance_scope: AssetBalanceScope,
}

#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::account::model::AccountId")]
struct EmbeddedAccount(AccountController);

impl norito::SerializePayload for EmbeddedAccount {
    fn serialize(&self, writer: &mut norito::core::Encoder<'_>) -> Result<(), norito::Error> {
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

#[derive(norito::Encode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::kagemusha_wallet_v1::ReserveOwner")]
struct Owner {
    scheme: Digest,
    asset: Digest,
}

fn encode<T: norito::NoritoSerialize>(value: &T) -> Checked<Vec<u8>> {
    norito::encode_canonical(value).map_err(|_| 700)
}

fn decode<T>(bytes: &[u8], code: u32) -> Checked<T>
where
    T: norito::NoritoSerialize + for<'de> norito::NoritoDeserialize<'de>,
{
    let row =
        norito::decode_canonical_with_limits(bytes, norito::canonical_decode_limits(bytes.len()))
            .map_err(|_| code)?;
    if encode(&row)? != bytes {
        return Err(code);
    }
    Ok(row)
}

/// The old address of a controller and its new ID by the published rule.
fn derived(controller: &AccountController) -> Checked<(String, AccountId)> {
    let raw = predecessor_id_bytes(controller).map_err(|_| 705u32)?;
    let old = retired_literal(&raw, TAIRA_DISCRIMINANT).map_err(|_| 706u32)?;
    let new = controller.account_id().map_err(|_| 707u32)?;
    if !new.is_bound_to(controller) {
        return Err(709);
    }
    Ok((old, new))
}

/// The new ID of a reserve. It holds money, so it must be an account now.
fn target(
    controller: &AccountController,
    addresses: &BTreeMap<String, String>,
) -> Checked<AccountId> {
    let (old, new) = derived(controller)?;
    let literal = norito::json::to_value(&new).map_err(|_| 708u32)?;
    let literal = literal.as_str().ok_or(708u32)?;
    if addresses.get(&old).map(String::as_str) != Some(literal) {
        return Err(709);
    }
    Ok(new)
}

/// The new ID of an account that a receipt names.
///
/// The receipt binds the controller, so in both releases only the same keys can use it. The
/// account may have another key since, or it may be gone. Then `addresses` names its successor
/// or nobody, and neither is bound to the receipt.
fn party(
    controller: &AccountController,
    addresses: &BTreeMap<String, String>,
) -> Checked<AccountId> {
    let (old, new) = derived(controller)?;
    if let Some(listed) = addresses.get(&old) {
        // A protocol account has no key, so its ID does not follow from the controller.
        let listed = AccountId::parse_encoded(listed).map_err(|_| 709u32)?;
        if listed.class() == AccountClass::Protocol {
            return Err(709);
        }
    }
    Ok(new)
}

fn original_digest(controller: &AccountController) -> Checked<Digest> {
    Ok(kagemusha_wallet_digest_v1(
        KagemushaWalletDigestRoleV1::Account,
        &encode(&EmbeddedAccount(controller.clone()))?,
    ))
}

impl Original {
    fn read(key: Key, bytes: &[u8]) -> Checked<Self> {
        let row: Self = decode(bytes, 701)?;
        row.scheme.validate().map_err(|_| 702u32)?;
        row.asset.validate().map_err(|_| 703u32)?;
        if row.scheme.network_id != TAIRA_NETWORK_ID_V1
            || key
                != Key::from_parts(
                    REGISTRATION,
                    row.scheme.scheme_id(),
                    row.asset.asset_digest(),
                    [0; 32],
                )
        {
            return Err(704);
        }
        Ok(row)
    }
}

#[derive(Default)]
struct Custody {
    rows: Wallet,
    references: BTreeMap<Key, u64>,
}

impl Custody {
    fn record(&mut self, key: Key, old: &Original, target: Option<&AccountId>) -> Checked<()> {
        let (_, scheme, asset, _) = key.components();
        let definition = &old.asset.asset;
        let (registration, account, bucket) = match target {
            Some(id) => (
                encode(&Registration {
                    scheme: old.scheme,
                    asset: old.asset.clone(),
                    reserve: id.clone(),
                    balance_scope: old.balance_scope,
                })?,
                kagemusha_wallet_account_digest_v1(id).map_err(|_| 710u32)?,
                encode(&AssetId::with_scope(
                    definition.clone(),
                    id.clone(),
                    old.balance_scope,
                ))?,
            ),
            None => (
                encode(old)?,
                original_digest(&old.reserve)?,
                encode(&EmbeddedBucket {
                    account: old.reserve.clone(),
                    definition: definition.clone(),
                    scope: old.balance_scope,
                })?,
            ),
        };
        let namespace = *Hash::new(b"iroha:kagemusha:ledger-custody-index:v1\0").as_ref();
        let owner = Hash::new_from_chunks(&[b"iroha:kagemusha:reserve-asset:v1\0", &bucket]);
        let owner_key = Key::from_parts(OWNER, namespace, *owner.as_ref(), [0; 32]);
        if self.rows.insert(key, registration).is_some()
            || self
                .rows
                .insert(owner_key, encode(&Owner { scheme, asset })?)
                .is_some()
        {
            return Err(711);
        }
        let definition = Hash::new_from_chunks(&[
            b"iroha:kagemusha:reserve-definition:v1\0",
            &encode(definition)?,
        ]);
        for (tag, digest) in [(ACCOUNT, account), (DEFINITION, *definition.as_ref())] {
            let count = self
                .references
                .entry(Key::from_parts(tag, namespace, digest, [0; 32]))
                .or_default();
            *count = count.checked_add(1).ok_or(712u32)?;
        }
        Ok(())
    }

    fn finish(mut self) -> Checked<Wallet> {
        for (key, count) in self.references {
            self.rows.insert(key, encode(&count)?);
        }
        Ok(self.rows)
    }
}

fn permanent(key: Key) -> bool {
    matches!(
        key.components().0,
        REGISTRATION | OWNER | ACCOUNT | DEFINITION
    )
}

// These embedded account payloads are part of the authenticated historical
// receipt, not replaceable live account references. Their digests MUST stay
// over the original frames even after the reserve itself is rekeyed.
#[derive(norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::kagemusha_wallet_v1::LoadCharge")]
pub(super) struct OriginalCharge {
    pub(super) quote: KagemushaWalletChargeQuoteV1,
    pub(super) beneficiary: AccountController,
}

#[derive(norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::kagemusha_wallet_v1::LoadCommand")]
pub(super) struct OriginalCommand {
    pub(super) scheme: Digest,
    pub(super) wallet: Digest,
    pub(super) asset: Digest,
    pub(super) ordinal: u128,
    pub(super) request_id: Digest,
    pub(super) amount: u128,
    pub(super) charge: Option<OriginalCharge>,
}

#[derive(norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::kagemusha_wallet_v1::Issuance")]
pub(super) struct OriginalIssuance {
    pub(super) command: OriginalCommand,
    pub(super) payer: AccountController,
    pub(super) body: KagemushaWalletLoadReceiptV1,
}

#[derive(norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::kagemusha_wallet_v1::VerifierInstallation")]
struct Installation {
    version: u16,
    scheme: Digest,
    authorizing_asset: Digest,
    manifest: Digest,
    original: Vec<u8>,
}

fn registration(rows: &Wallet, scheme: Digest, asset: Digest) -> Checked<Original> {
    let key = Key::from_parts(REGISTRATION, scheme, asset, [0; 32]);
    Original::read(key, rows.get(&key).ok_or(721u32)?)
}

// The original WSV's transaction_hash() returns current_network_entrypoint_hash.
// RetainedHistory validates ordering, uniqueness and the complete replay index.
fn executed(history: &RetainedHistory, id: Digest) -> Checked<u64> {
    let rows = history.receipts();
    let index = rows
        .binary_search_by_key(&id, |r| r.entrypoint)
        .map_err(|_| 722u32)?;
    let row = &rows[index];
    if row.anonymous || row.rejected || row.height < 2 {
        return Err(723);
    }
    Ok(row.height)
}

impl OriginalIssuance {
    fn map_accounts(&self, addresses: &BTreeMap<String, String>) -> Checked<Issuance> {
        let cmd = &self.command;
        let charge = match &cmd.charge {
            Some(old) => Some(LoadCharge {
                quote: old.quote,
                beneficiary: party(&old.beneficiary, addresses)?,
            }),
            None => None,
        };
        Ok(Issuance {
            command: LoadCommand {
                scheme: cmd.scheme,
                wallet: cmd.wallet,
                asset: cmd.asset,
                ordinal: cmd.ordinal,
                request_id: cmd.request_id,
                amount: cmd.amount,
                charge,
            },
            payer: party(&self.payer, addresses)?,
            body: self.body.clone(),
        })
    }

    fn opening(
        &self,
        key: &Key,
        original: &[u8],
        current: &Issuance,
        snapshot: Digest,
        through: u64,
    ) -> Checked<(Key, Vec<u8>)> {
        stage_adopted_load(
            snapshot,
            through,
            original,
            key,
            current,
            self.payer.clone(),
            self.command.charge.as_ref().map(|c| c.beneficiary.clone()),
        )
        .map_err(|_| 746)
    }

    fn check(
        &self,
        key: Key,
        rows: &Wallet,
        addresses: &BTreeMap<String, String>,
        history: &RetainedHistory,
    ) -> Checked<()> {
        let body = &self.body;
        let cmd = &self.command;
        body.require_charge_quote(cmd.charge.as_ref().map(|c| &c.quote))
            .map_err(|_| 724u32)?;
        if key != Key::from_parts(ISSUANCE, body.scheme_id, body.wallet_id, body.request_id)
            || cmd.scheme != body.scheme_id
            || cmd.wallet != body.wallet_id
            || cmd.asset != body.asset_digest
            || cmd.ordinal != body.ordinal
            || cmd.request_id != body.request_id
            || cmd.amount != body.amount
        {
            return Err(725);
        }
        party(&self.payer, addresses)?;
        if body.payer_account_digest != original_digest(&self.payer)? {
            return Err(726);
        }
        if executed(history, body.transaction_hash)? != body.block_height {
            return Err(727);
        }
        let registered = registration(rows, cmd.scheme, cmd.asset)?;
        if let Some(charge) = &cmd.charge {
            party(&charge.beneficiary, addresses)?;
            let quote = &charge.quote;
            if quote.body.beneficiary_account_digest != original_digest(&charge.beneficiary)? {
                return Err(728);
            }
            let cert = Key::from_parts(
                CERTIFICATE,
                cmd.scheme,
                quote.body.signer_certificate,
                [0; 32],
            );
            let signer: KagemushaWalletSignerCertificateV1 =
                decode(rows.get(&cert).ok_or(729u32)?, 730)?;
            quote
                .verify(&registered.scheme, &signer)
                .map_err(|_| 731u32)?;
        }
        Ok(())
    }
}

/// The caller authenticates the complete source snapshot and history. Join
/// those exact records here. A locally consistent event proof alone supplies
/// neither an execution certificate nor authority to mint another claim.
fn claims(
    rows: &Wallet,
    addresses: &BTreeMap<String, String>,
    history: &RetainedHistory,
) -> Checked<()> {
    let schemes: BTreeSet<_> = rows
        .keys()
        .filter_map(|key| {
            let (kind, scheme, _, _) = key.components();
            (kind == REGISTRATION).then_some(scheme)
        })
        .collect();
    let mut wallets = BTreeMap::new();
    let mut paths = BTreeMap::new();
    let mut roots = BTreeMap::new();
    for (&key, bytes) in rows {
        let (tag, scheme, _, _) = key.components();
        if tag == ADOPTED_OPENING {
            return Err(745);
        }
        if permanent(key) || tag == ISSUANCE {
            continue;
        }
        validate_row(&key, bytes).map_err(|_| 800 + u32::from(tag))?;
        match tag {
            WALLET => {
                let wallet: WalletRecord = decode(bytes, 732)?;
                registration(rows, scheme, wallet.asset)?;
                wallets.insert(key, (wallet, BTreeSet::new()));
            }
            UNLOAD | FEE => {
                let payout: KagemushaWalletPayoutRecordV1 = decode(bytes, 733)?;
                if !schemes.contains(&scheme) || payout.key.ledger_key(scheme) != key {
                    return Err(734);
                }
                executed(history, payout.transaction)?;
            }
            INSTALLATION => {
                let pack: Installation = decode(bytes, 735)?;
                registration(rows, scheme, pack.authorizing_asset)?;
            }
            EVENT_PATH => {
                let path: KagemushaLoadEventPathV1 = decode(bytes, 736)?;
                if paths
                    .insert(*path.receipt_digest(), path.height())
                    .is_some()
                    || roots
                        .insert(path.height(), path.commitment())
                        .is_some_and(|other| other != path.commitment())
                {
                    return Err(737);
                }
            }
            _ => {}
        }
    }
    for (&key, bytes) in rows {
        if key.components().0 != ISSUANCE {
            continue;
        }
        let load: OriginalIssuance = decode(bytes, 738)?;
        load.check(key, rows, addresses, history)?;
        let body = &load.body;
        let wallet_key = Key::from_parts(WALLET, body.scheme_id, body.wallet_id, [0; 32]);
        let (wallet, seen) = wallets.get_mut(&wallet_key).ok_or(739u32)?;
        if wallet.asset != body.asset_digest
            || body.ordinal >= wallet.next_load
            || !seen.insert(body.ordinal)
        {
            return Err(740);
        }
        let receipt = body.receipt_digest().map_err(|_| 741u32)?;
        if paths.remove(&receipt) != Some(body.block_height) {
            return Err(742);
        }
    }
    if !paths.is_empty()
        || wallets
            .values()
            .any(|(w, ordinals)| ordinals.len() as u128 != w.next_load)
    {
        return Err(743);
    }
    Ok(())
}

/// The caller pins both original bytes and the projected issue's identity.
/// Derive *all* custody rows from the original registrations, then compare the
/// complete issue subset separately. Never extend the ledger with guesses.
///
/// `projection` is an independent export of one issue. The conversion of a seat's own State
/// has none: there every row comes from `original`, and each check below still applies.
pub(super) fn merge(
    original: &Wallet,
    projection: Option<&Wallet>,
    addresses: &BTreeMap<String, String>,
    history: &[u8],
    source_snapshot: Digest,
) -> Checked<Wallet> {
    let _chain = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let issue = match projection {
        Some(rows) => {
            let (&first, _) = rows.first_key_value().ok_or(713u32)?;
            if first.components().0 != REGISTRATION {
                return Err(714);
            }
            let row = Original::read(first, original.get(&first).ok_or(715u32)?)?;
            Some(row.asset.asset)
        }
        None => None,
    };
    let mut source = Custody::default();
    let mut selected = Custody::default();
    let mut full = Custody::default();
    for (&key, bytes) in original {
        if key.components().0 != REGISTRATION {
            continue;
        }
        let row = Original::read(key, bytes)?;
        let target = target(&row.reserve, addresses)?;
        source.record(key, &row, None)?;
        full.record(key, &row, Some(&target))?;
        if issue.as_ref() == Some(&row.asset.asset) {
            selected.record(key, &row, Some(&target))?;
        }
    }
    if !original
        .iter()
        .filter(|(k, _)| permanent(**k))
        .eq(source.finish()?.iter())
    {
        return Err(716);
    }
    let mut merged = full.finish()?;
    if let Some(rows) = projection
        && (selected.finish()? != *rows || rows.iter().any(|(k, v)| merged.get(k) != Some(v)))
    {
        return Err(717);
    }
    let history = RetainedHistory::from_bytes(history).map_err(|_| 744u32)?;
    claims(original, addresses, &history)?;
    let mut expected = original.len();
    for (&key, bytes) in original {
        if permanent(key) {
            continue;
        }
        let value = if key.components().0 == ISSUANCE {
            let source: OriginalIssuance = decode(bytes, 738)?;
            let current = source.map_accounts(addresses)?;
            let (opening, proof) =
                source.opening(&key, bytes, &current, source_snapshot, history.through())?;
            if opening.components().0 != ADOPTED_OPENING || merged.insert(opening, proof).is_some()
            {
                return Err(747);
            }
            expected = expected.checked_add(1).ok_or(719u32)?;
            encode(&current)?
        } else {
            bytes.clone()
        };
        if merged.insert(key, value).is_some() {
            return Err(718);
        }
    }
    if merged.len() != expected {
        return Err(719);
    }
    // Reopen every pair from the finished map. The authenticated source
    // bytes, including the complete signed charge and receipt transcript,
    // determine precisely one opening at this source cut.
    for (&key, bytes) in original {
        if key.components().0 != ISSUANCE {
            continue;
        }
        let source: OriginalIssuance = decode(bytes, 738)?;
        let current: Issuance = decode(merged.get(&key).ok_or(748u32)?, 748)?;
        let (opening, proof) =
            source.opening(&key, bytes, &current, source_snapshot, history.through())?;
        if current != source.map_accounts(addresses)?
            || encode(&current.body)? != encode(&source.body)?
            || merged.get(&opening) != Some(&proof)
        {
            return Err(749);
        }
    }
    // The historical checks above do not confer native authority. Isolate
    // a current Core refusal of the complete immutable records from any
    // defect in the source, history, account census or projected issue.
    encoding::wallet_generation(&merged).map_err(|_| 720u32)?;
    Ok(merged)
}

/// The money of one ledger: rows, units and online charge of the loads for each scheme and
/// asset, and rows and units of the payouts for each scheme and kind.
#[derive(Debug, Default, PartialEq, Eq)]
struct Sums {
    loads: BTreeMap<(Digest, Digest), [u128; 3]>,
    payouts: BTreeMap<(Digest, u8), [u128; 2]>,
}

fn sums(
    rows: &Wallet,
    load: impl Fn(&[u8]) -> Checked<KagemushaWalletLoadReceiptV1>,
) -> Checked<Sums> {
    fn add<const N: usize>(sums: &mut [u128; N], more: [u128; N]) -> Checked<()> {
        for (sum, more) in sums.iter_mut().zip(more) {
            *sum = sum.checked_add(more).ok_or(1755u32)?;
        }
        Ok(())
    }
    let mut found = Sums::default();
    for (&key, bytes) in rows {
        let (kind, scheme, _, _) = key.components();
        match kind {
            ISSUANCE => {
                let body = load(bytes)?;
                let sums = found
                    .loads
                    .entry((body.scheme_id, body.asset_digest))
                    .or_default();
                add(sums, [1, body.amount, body.online_charge])?;
            }
            UNLOAD | FEE => {
                let payout: KagemushaWalletPayoutRecordV1 = decode(bytes, 1755)?;
                let sums = found.payouts.entry((scheme, kind)).or_default();
                add(sums, [1, payout.amount])?;
            }
            _ => {}
        }
    }
    Ok(found)
}

/// Compare the money of a finished ledger with its source. This does not use [`merge`].
///
/// # Errors
///
/// 1755 if a row does not decode or a sum is too large, 1756 if a sum or a count differs.
pub(super) fn verify_sums(source: &Wallet, target: &Wallet) -> Checked<()> {
    let before = sums(source, |bytes| {
        decode::<OriginalIssuance>(bytes, 1755).map(|row| row.body)
    })?;
    let after = sums(target, |bytes| {
        decode::<Issuance>(bytes, 1755).map(|row| row.body)
    })?;
    if before != after {
        return Err(1756);
    }
    Ok(())
}

#[cfg(test)]
#[path = "wallet/tests.rs"]
mod tests;
