//! Re-key the opaque state rows that hold a predecessor account ID.
//!
//! Contract records, SNS names and policies, consumed faucet claims and the
//! accounting rows of `SoraFS` are stored as bytes, so the World decoder cannot
//! notice an ID that still embeds its controller. A native program would miss
//! its account-keyed rows, no alias would resolve, and every consumed claim
//! could be claimed again.
//!
//! [`paths`] has one decision for each kind of row, and an unknown kind refuses
//! the State. Only the ID moves. Each contract record is mapped back and
//! compared with its source. A last look refuses any other row that still holds
//! a known account in a predecessor form, outside of what a caller of the
//! original network chose himself, see [`chosen`]. A bare public key is not an
//! ID and may remain.
//!
//! Anybody can store anything in a contract. The caller lets a contract row
//! without a rule go on byte for byte, and names it for the operators.
use super::{TAIRA_DISCRIMINANT, identities::unlisted};
use iroha_adoption_import::{
    decode_retired_literal,
    predecessor::{predecessor_controller, predecessor_id_bytes},
    retired_literal,
};
use iroha_core::sns::alias_auto_renew_storage_key;
use iroha_crypto::{Hash, HashOf, blake3_256, sha256};
use iroha_data_model::{
    account::{AccountAddress, AccountClass, AccountController, AccountId},
    alias_setup::{AliasAutoRenewConfigV1, AliasAutoRenewStateV1, AliasTargetV1},
    asset::{AssetBalanceScope, AssetDefinitionId, AssetId},
    sns::{
        ControllerType, NameAuctionStateV1, NameControllerV1, NameRecordV1, NameSelectorV1,
        NameStatus, PriceTierV1, ReservedNameV1, SuffixFeeSplitV1, SuffixPolicyV1, SuffixStatus,
        record_storage_key,
    },
    transaction::SignedTransaction,
};
use iroha_model_base::{metadata::Metadata, state_path::StatePath};
use ivm_abi::{
    codec::decode_canonical_norito,
    pointer_abi::{PointerType, encode_tlv, validate_tlv_bytes},
    state_value::{StateValueAtomV1 as Atom, decode_canonical_state_value_record_v1},
};
use norito::core::{Header, frame_bare_with_header_flags, header_flags::COMPACT_LEN};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    str,
};

#[path = "state_rows/archive.rs"]
mod archive;
#[path = "state_rows/chosen.rs"]
mod chosen;
#[path = "state_rows/paths.rs"]
mod paths;
#[path = "state_rows/retail.rs"]
mod retail;
#[path = "state_rows/sorafs.rs"]
mod sorafs;

pub(super) use archive::Stay;
use paths::Rule;

type Checked<T> = Result<T, u32>;
type Addresses = BTreeMap<String, String>;

const CONTRACT: &str = "sc";
const SNS: &str = "sns";
/// Consumed faucet claims. The key binds the authority's own encoding.
const CLAIM: &str = "faucet_claim_consumed_v1";
const CLAIM_KEY_DOMAIN: &[u8] = b"iroha.faucet.claim.consumed.key.v1\0";
/// What an account pinned and what it stored lately. The end of the path is a
/// digest over the framed account ID, and the value only counts.
const PINS: &str = "sorafs_pin_accounting_v1";
const UPLOADS: &str = "da_ingest_quota_v1";
const COMMITMENT_DOMAIN: &[u8] = b"iroha:taira:rekeyed-state-rows:v1\0";

#[derive(norito::codec::Encode, norito::codec::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::sns::NameControllerV1")]
struct Controller {
    controller_type: ControllerType,
    // The predecessor's canonical address bytes: header, class and controller.
    account_address: Option<Vec<u8>>,
    resolver_template_id: Option<String>,
    payload: Metadata,
}

#[derive(norito::codec::Encode, norito::codec::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::sns::NameRecordV1")]
struct Name {
    selector: NameSelectorV1,
    name_hash: [u8; 32],
    owner: AccountController,
    ownership_generation: u64,
    controllers: Vec<Controller>,
    status: NameStatus,
    pricing_class: u8,
    registered_at_ms: u64,
    expires_at_ms: u64,
    grace_expires_at_ms: u64,
    redemption_expires_at_ms: u64,
    metadata: Metadata,
    auction: Option<NameAuctionStateV1>,
}

#[derive(norito::codec::Encode, norito::codec::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::sns::ReservedNameV1")]
struct Reserved {
    normalized_label: String,
    assigned_to: Option<AccountController>,
    release_at_ms: Option<u64>,
    note: String,
}

#[derive(norito::codec::Encode, norito::codec::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::sns::SuffixPolicyV1")]
struct Policy {
    suffix_id: u16,
    suffix: String,
    steward: AccountController,
    status: SuffixStatus,
    min_term_years: u8,
    max_term_years: u8,
    grace_period_days: u16,
    redemption_period_days: u16,
    referral_cap_bps: u16,
    reserved_labels: Vec<Reserved>,
    payment_asset_id: String,
    pricing: Vec<PriceTierV1>,
    fee_split: SuffixFeeSplitV1,
    fund_splitter_account: AccountController,
    policy_version: u16,
    metadata: Metadata,
}

#[derive(norito::codec::Encode, norito::codec::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::alias_setup::AliasAutoRenewStateV1")]
struct Renewal {
    version: u8,
    target: AliasTargetV1,
    owner: AccountController,
    revision: u64,
    config: Option<AliasAutoRenewConfigV1>,
    failure_count: u32,
    next_retry_at_ms: Option<u64>,
    suspended_reason: Option<String>,
}

// Mirrors the private record in iroha_core's tx.rs, for either account form.
#[derive(norito::codec::Encode, norito::codec::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::tx::FaucetClaimConsumptionRecordV1")]
struct OldClaim {
    marker_version: u64,
    authority: AccountController,
    semantic_hash: [u8; 32],
    first_transaction_hash: HashOf<SignedTransaction>,
}

#[derive(norito::codec::Encode, norito::codec::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::tx::FaucetClaimConsumptionRecordV1")]
struct NewClaim {
    marker_version: u64,
    authority: AccountId,
    semantic_hash: [u8; 32],
    first_transaction_hash: HashOf<SignedTransaction>,
}

/// The predecessor's name of a balance, around its embedded controller.
#[derive(norito::codec::Encode, norito::codec::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::asset::id::model::AssetId")]
struct Balance {
    account: AccountController,
    definition: AssetDefinitionId,
    scope: AssetBalanceScope,
}

fn exact<T>(raw: &[u8], code: u32) -> Checked<T>
where
    T: norito::codec::Encode + norito::codec::Decode,
{
    let limits = norito::canonical_decode_limits(raw.len());
    let row = norito::with_decode_limits_scope(limits, || norito::codec::decode_adaptive::<T>(raw))
        .map_err(|_| code)?;
    if norito::codec::Encode::encode(&row) != raw {
        return Err(code);
    }
    Ok(row)
}

fn bare<T>(row: &T, code: u32) -> Checked<Vec<u8>>
where
    T: norito::codec::Encode + norito::codec::Decode + PartialEq,
{
    let raw = norito::codec::Encode::encode(row);
    if exact::<T>(&raw, code)? != *row {
        return Err(code);
    }
    Ok(raw)
}

fn claim_path(authority: &[u8], semantic: &[u8; 32]) -> String {
    let key = Hash::new_from_chunks(&[CLAIM_KEY_DOMAIN, authority, semantic]);
    format!("{CLAIM}/{}", hex::encode(key.as_ref()))
}

/// The contract whose storage holds a row: the digest of its address in hex.
pub(super) fn contract(path: &StatePath) -> Option<&str> {
    if paths::rule(path) != Some(Rule::Contract) {
        return None;
    }
    path.as_ref().split('/').nth(1)
}

/// The framed account ID of the original network, around its embedded controller.
fn framed_id(old: &AccountController) -> Checked<Vec<u8>> {
    let own = norito::encode_canonical(old).map_err(|_| 1613u32)?;
    let body = own.get(Header::SIZE..).ok_or(1613u32)?;
    frame_bare_with_header_flags::<AccountId>(body, COMPACT_LEN).map_err(|_| 1613)
}

/// The controller of an old text address.
fn controller(literal: &str) -> Checked<AccountController> {
    let bytes = decode_retired_literal(literal, TAIRA_DISCRIMINANT).map_err(|_| 1613u32)?;
    predecessor_controller(&bytes).map_err(|_| 1613)
}

/// Visit every pointer in source order, including those inside nested lists.
fn each_pointer(
    atoms: &mut [Atom],
    visit: &mut impl FnMut(&mut Vec<u8>) -> Checked<()>,
) -> Checked<()> {
    let mut pending = vec![atoms.iter_mut()];
    while let Some(mut level) = pending.pop() {
        let Some(atom) = level.next() else { continue };
        pending.push(level);
        match atom {
            Atom::Pointer(raw) => visit(raw)?,
            Atom::List(items) => pending.extend(items.iter_mut().rev().map(|item| item.iter_mut())),
            _ => {}
        }
    }
    Ok(())
}

/// Row counts of one conversion, and a digest over every changed row.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Summary {
    pub(super) contract_rows: usize,
    pub(super) contract_keys: usize,
    pub(super) contract_values: usize,
    pub(super) names: usize,
    pub(super) policies: usize,
    pub(super) claims: usize,
    pub(super) renewals: usize,
    /// Changed native rows of `SoraFS`, of the storage quota and of retail limits.
    pub(super) sorafs: usize,
    /// Distinct accounts re-keyed.
    pub(super) accounts: usize,
    /// Accounts that no typed table lists. Their ID follows from their key.
    pub(super) unlisted: usize,
    pub(super) commitment: [u8; 32],
}

pub(super) struct Rekey<'a> {
    addresses: &'a Addresses,
    ids: BTreeMap<AccountController, AccountId>,
    unlisted: usize,
    // The active reserve policy's digest before and after re-keying it.
    reserve_policies: BTreeMap<[u8; 32], [u8; 32]>,
    // The same for the policies of retail limits.
    retail_policies: BTreeMap<[u8; 32], [u8; 32]>,
    // Old addresses that only another table names. One can be gone from `addresses`.
    others: Option<&'a BTreeSet<String>>,
    // The digest of every known framed account ID, before and after.
    digests: Option<BTreeMap<String, String>>,
    counts: Summary,
    digest: Sha256,
}

impl<'a> Rekey<'a> {
    /// Start a conversion. `rows` are all stored values, current and undo.
    pub(super) fn new<'r>(
        addresses: &'a Addresses,
        rows: impl Iterator<Item = (&'r StatePath, &'r [u8])>,
    ) -> Checked<Self> {
        let mut digest = Sha256::new();
        digest.update(COMMITMENT_DOMAIN);
        let mut rekey = Self {
            addresses,
            ids: BTreeMap::new(),
            unlisted: 0,
            reserve_policies: BTreeMap::new(),
            retail_policies: BTreeMap::new(),
            others: None,
            digests: None,
            counts: Summary::default(),
            digest,
        };
        for (path, raw) in rows {
            rekey.learn_reserve_policy(path, raw)?;
            rekey.learn_retail_policy(path, raw)?;
        }
        Ok(rekey)
    }

    /// Name more old accounts that a key can stand for.
    pub(super) fn with(mut self, others: &'a BTreeSet<String>) -> Self {
        self.others = Some(others);
        self
    }

    fn identity(&mut self, old: &AccountController) -> Checked<AccountId> {
        if let Some(id) = self.ids.get(old) {
            return Ok(id.clone());
        }
        let (id, listed) = self.resolve(old)?;
        self.unlisted += usize::from(!listed);
        self.ids.insert(old.clone(), id.clone());
        Ok(id)
    }

    // The new ID is a commitment to the controller found in the row itself.
    // The address table can confirm it but can never choose another owner. A
    // protocol account has no controller: its predecessor form is a key that
    // nobody holds, and only the row or the rule of its kind gives its new ID.
    // The second answer says whether the table names the account.
    fn resolve(&self, old: &AccountController) -> Checked<(AccountId, bool)> {
        let bytes = predecessor_id_bytes(old).map_err(|_| 1600u32)?;
        let literal = retired_literal(&bytes, TAIRA_DISCRIMINANT).map_err(|_| 1600u32)?;
        let own = old.account_id().map_err(|_| 1600u32)?;
        if !own.is_bound_to(old) {
            return Err(1601);
        }
        let listed = self.addresses.get(&literal);
        let id = match listed {
            Some(listed) if *listed == own.to_string() => own,
            Some(listed) => AccountId::parse_encoded(listed).map_err(|_| 1601u32)?,
            None => unlisted(&literal).map_err(|_| 1601u32)?,
        };
        if !id.is_bound_to(old) && id.class() != AccountClass::Protocol {
            return Err(1601);
        }
        Ok((id, listed.is_some()))
    }

    /// The new digest of a framed account ID, or nothing if no known account has the old one.
    fn account_digest(&mut self, old: &str) -> Checked<Option<String>> {
        if let Some(digests) = &self.digests {
            return Ok(digests.get(old).cloned());
        }
        let others = self.others.into_iter().flatten();
        let mut digests = BTreeMap::new();
        for literal in self.addresses.keys().chain(others) {
            let old = controller(literal)?;
            let (id, _) = self.resolve(&old)?;
            let new = norito::encode_canonical(&id).map_err(|_| 1621u32)?;
            digests.insert(
                hex::encode(blake3_256(framed_id(&old)?)),
                hex::encode(blake3_256(new)),
            );
        }
        let new = digests.get(old).cloned();
        self.digests = Some(digests);
        Ok(new)
    }

    /// Give a counter the key of the new ID. The value holds two numbers.
    fn counter(&mut self, path: &StatePath, raw: &[u8]) -> Checked<(StatePath, Vec<u8>)> {
        let key = self.counter_path(path)?.ok_or(1621u32)?;
        Ok((key, raw.to_vec()))
    }

    fn counter_path(&mut self, path: &StatePath) -> Checked<Option<StatePath>> {
        let (kind, old) = path.as_ref().rsplit_once('/').ok_or(1621u32)?;
        self.account_digest(old)?
            .map(|new| format!("{kind}/{new}").parse().map_err(|_| 1621))
            .transpose()
    }

    fn account_pointer(&mut self, payload: &[u8]) -> Checked<Vec<u8>> {
        // The predecessor framed its AccountId by name, around the controller.
        let body = payload.get(Header::SIZE..).ok_or(1602u32)?;
        if frame_bare_with_header_flags::<AccountId>(body, COMPACT_LEN).map_err(|_| 1602u32)?
            != payload
            || decode_canonical_norito::<AccountId>(payload).is_ok()
        {
            return Err(1602);
        }
        let frame = frame_bare_with_header_flags::<AccountController>(body, COMPACT_LEN)
            .map_err(|_| 1602u32)?;
        let old: AccountController = decode_canonical_norito(&frame).map_err(|_| 1602u32)?;
        let id = self.identity(&old)?;
        let new = norito::encode_canonical(&id).map_err(|_| 1602u32)?;
        if decode_canonical_norito::<AccountId>(&new).map_err(|_| 1602u32)? != id {
            return Err(1602);
        }
        encode_tlv(PointerType::AccountId, &new).map_err(|_| 1602)
    }

    /// The balance keeps its definition and its scope. Only its owner moves.
    fn asset_pointer(&mut self, payload: &[u8]) -> Checked<Vec<u8>> {
        if decode_canonical_norito::<AssetId>(payload).is_ok() {
            return Err(1618);
        }
        let old: Balance = decode_canonical_norito(payload).map_err(|_| 1618u32)?;
        let owner = self.identity(&old.account)?;
        let id = AssetId::with_scope(old.definition, owner, old.scope);
        let new = norito::encode_canonical(&id).map_err(|_| 1618u32)?;
        if decode_canonical_norito::<AssetId>(&new).map_err(|_| 1618u32)? != id {
            return Err(1618);
        }
        encode_tlv(PointerType::AssetId, &new).map_err(|_| 1618)
    }

    /// Re-key one canonical record. `None` means that it holds no account ID.
    fn record(&mut self, raw: &[u8]) -> Checked<Option<Vec<u8>>> {
        let mut record = decode_canonical_state_value_record_v1(raw).map_err(|_| 1603u32)?;
        if norito::encode_canonical(&record).map_err(|_| 1603u32)? != raw {
            return Err(1603);
        }
        let mut originals = Vec::new();
        each_pointer(&mut record.atoms, &mut |pointer| {
            let tlv = validate_tlv_bytes(pointer).map_err(|_| 1604u32)?;
            match tlv.type_id {
                PointerType::AccountId => {
                    let new = self.account_pointer(tlv.payload)?;
                    originals.push(std::mem::replace(pointer, new));
                }
                PointerType::AssetId => {
                    let new = self.asset_pointer(tlv.payload)?;
                    originals.push(std::mem::replace(pointer, new));
                }
                // Structured values can embed an ID at a depth this review has
                // not examined. None occurs in the reviewed history.
                PointerType::NoritoBytes
                | PointerType::AxtDescriptor
                | PointerType::ProofBlob
                | PointerType::SoracloudRequest
                | PointerType::SoracloudResponse
                | PointerType::AxtAnchoredSpendV1 => return Err(1605),
                _ => {}
            }
            Ok(())
        })?;
        if originals.is_empty() {
            return Ok(None);
        }
        let new = norito::encode_canonical(&record).map_err(|_| 1603u32)?;
        // Put the original pointers back into an independent decoding.
        let mut check = decode_canonical_state_value_record_v1(&new).map_err(|_| 1606u32)?;
        let mut originals = originals.into_iter();
        each_pointer(&mut check.atoms, &mut |pointer| {
            if matches!(
                validate_tlv_bytes(pointer).map_err(|_| 1606u32)?.type_id,
                PointerType::AccountId | PointerType::AssetId
            ) {
                *pointer = originals.next().ok_or(1606u32)?;
            }
            Ok(())
        })?;
        if originals.next().is_some()
            || norito::encode_canonical(&check).map_err(|_| 1606u32)? != raw
        {
            return Err(1606);
        }
        Ok(Some(new))
    }

    /// Re-key the map key at the end of a contract state path.
    fn contract_path(&mut self, path: &StatePath) -> Checked<StatePath> {
        let parts: Vec<&str> = path.as_ref().split('/').collect();
        match parts[..] {
            [CONTRACT, _, _] => Ok(path.clone()),
            [CONTRACT, contract, state, key] => {
                let raw = hex::decode(key).map_err(|_| 1607u32)?;
                if hex::encode(&raw) != key {
                    return Err(1607);
                }
                self.record(&raw)?.map_or_else(
                    || Ok(path.clone()),
                    |new| {
                        format!("{CONTRACT}/{contract}/{state}/{}", hex::encode(new))
                            .parse()
                            .map_err(|_| 1607)
                    },
                )
            }
            _ => Err(1607),
        }
    }

    fn name(&mut self, path: &StatePath, raw: &[u8]) -> Checked<Vec<u8>> {
        let old: Name = exact(raw, 1608)?;
        if old.name_hash != old.selector.name_hash() || record_storage_key(&old.selector) != *path {
            return Err(1608);
        }
        let mut controllers = Vec::with_capacity(old.controllers.len());
        for entry in old.controllers {
            let account_address = entry
                .account_address
                .map(|bytes| {
                    let controller = predecessor_controller(&bytes).map_err(|_| 1609u32)?;
                    if predecessor_id_bytes(&controller).map_err(|_| 1609u32)? != bytes {
                        return Err(1609);
                    }
                    let id = self.identity(&controller)?;
                    AccountAddress::from_account_id(&id).map_err(|_| 1609u32)
                })
                .transpose()?;
            controllers.push(NameControllerV1 {
                controller_type: entry.controller_type,
                account_address,
                resolver_template_id: entry.resolver_template_id,
                payload: entry.payload,
            });
        }
        bare(
            &NameRecordV1 {
                owner: self.identity(&old.owner)?,
                selector: old.selector,
                name_hash: old.name_hash,
                ownership_generation: old.ownership_generation,
                controllers,
                status: old.status,
                pricing_class: old.pricing_class,
                registered_at_ms: old.registered_at_ms,
                expires_at_ms: old.expires_at_ms,
                grace_expires_at_ms: old.grace_expires_at_ms,
                redemption_expires_at_ms: old.redemption_expires_at_ms,
                metadata: old.metadata,
                auction: old.auction,
            },
            1608,
        )
    }

    /// The order to renew a name. Its owner pays, so a wrong owner would end the name.
    fn renewal(&mut self, path: &StatePath, raw: &[u8]) -> Checked<Vec<u8>> {
        let old: Renewal = exact(raw, 1622)?;
        let key = alias_auto_renew_storage_key(&old.target).map_err(|_| 1622u32)?;
        if old.version != AliasAutoRenewStateV1::VERSION || key != *path {
            return Err(1622);
        }
        bare(
            &AliasAutoRenewStateV1 {
                version: old.version,
                target: old.target,
                owner: self.identity(&old.owner)?,
                revision: old.revision,
                config: old.config,
                failure_count: old.failure_count,
                next_retry_at_ms: old.next_retry_at_ms,
                suspended_reason: old.suspended_reason,
            },
            1622,
        )
    }

    fn policy(&mut self, path: &StatePath, raw: &[u8]) -> Checked<Vec<u8>> {
        let old: Policy = exact(raw, 1610)?;
        if path.as_ref() != format!("{SNS}/policies/{}", old.suffix_id) {
            return Err(1610);
        }
        let mut reserved_labels = Vec::with_capacity(old.reserved_labels.len());
        for label in old.reserved_labels {
            reserved_labels.push(ReservedNameV1 {
                normalized_label: label.normalized_label,
                assigned_to: label
                    .assigned_to
                    .map(|owner| self.identity(&owner))
                    .transpose()?,
                release_at_ms: label.release_at_ms,
                note: label.note,
            });
        }
        bare(
            &SuffixPolicyV1 {
                suffix_id: old.suffix_id,
                suffix: old.suffix,
                steward: self.identity(&old.steward)?,
                status: old.status,
                min_term_years: old.min_term_years,
                max_term_years: old.max_term_years,
                grace_period_days: old.grace_period_days,
                redemption_period_days: old.redemption_period_days,
                referral_cap_bps: old.referral_cap_bps,
                reserved_labels,
                payment_asset_id: old.payment_asset_id,
                pricing: old.pricing,
                fee_split: old.fee_split,
                fund_splitter_account: self.identity(&old.fund_splitter_account)?,
                policy_version: old.policy_version,
                metadata: old.metadata,
            },
            1610,
        )
    }

    fn claim(&mut self, path: &StatePath, raw: &[u8]) -> Checked<(StatePath, Vec<u8>)> {
        let old: OldClaim = exact(raw, 1611)?;
        let authority = norito::codec::Encode::encode(&old.authority);
        if path.as_ref() != claim_path(&authority, &old.semantic_hash) {
            return Err(1611);
        }
        let new = NewClaim {
            marker_version: old.marker_version,
            authority: self.identity(&old.authority)?,
            semantic_hash: old.semantic_hash,
            first_transaction_hash: old.first_transaction_hash,
        };
        let authority = norito::codec::Encode::encode(&new.authority);
        let key = claim_path(&authority, &new.semantic_hash);
        let bytes = norito::codec::Encode::encode(&new);
        let check: NewClaim = exact(&bytes, 1611)?;
        if check.authority != new.authority {
            return Err(1611);
        }
        Ok((key.parse().map_err(|_| 1611u32)?, bytes))
    }

    /// Re-key one row that goes on.
    ///
    /// Ask [`Self::stays`] first. [`Traces::holds`] finds a row that still has an old ID.
    ///
    /// # Errors
    ///
    /// 1619: nobody decided about this kind of row. 1620: a row of this kind cannot exist today,
    /// and no rule can convert it. Every other code belongs to one rule.
    pub(super) fn row(&mut self, path: StatePath, raw: Vec<u8>) -> Checked<(StatePath, Vec<u8>)> {
        let (key, value) = match paths::rule(&path).ok_or(1619u32)? {
            Rule::Contract => {
                let key = self.contract_path(&path)?;
                let value = self.record(&raw)?;
                self.counts.contract_rows += 1;
                self.counts.contract_keys += usize::from(key != path);
                self.counts.contract_values += usize::from(value.is_some());
                (key, value.unwrap_or_else(|| raw.clone()))
            }
            Rule::Convert => self.convert(&path, &raw)?,
            Rule::Carry | Rule::Signed | Rule::Multisig => return Ok((path, raw)),
            Rule::Archive | Rule::Closed => return Err(1620),
        };
        if key != path || value != raw {
            for part in [
                path.as_ref().as_bytes(),
                &raw,
                key.as_ref().as_bytes(),
                &value,
            ] {
                self.digest.update((part.len() as u64).to_be_bytes());
                self.digest.update(part);
            }
        }
        Ok((key, value))
    }

    /// The typed rule of a native kind. The assets have theirs in `asset_state`.
    fn convert(&mut self, path: &StatePath, raw: &[u8]) -> Checked<(StatePath, Vec<u8>)> {
        let mut parts = path.as_ref().split('/');
        let value = match (parts.next(), parts.next()) {
            (Some(SNS), Some("records")) => {
                self.counts.names += 1;
                self.name(path, raw)?
            }
            (Some(SNS), Some("policies")) => {
                self.counts.policies += 1;
                self.policy(path, raw)?
            }
            (Some(SNS), Some("auto_renew")) => {
                self.counts.renewals += 1;
                self.renewal(path, raw)?
            }
            (Some(CLAIM), _) => {
                self.counts.claims += 1;
                return self.claim(path, raw);
            }
            (Some(PINS | UPLOADS), _) => {
                self.counts.sorafs += 1;
                return self.counter(path, raw);
            }
            _ => {
                let value = match self.retail(path, raw)? {
                    Some(value) => value,
                    None => self.sorafs(path, raw)?.ok_or(1619u32)?,
                };
                self.counts.sorafs += usize::from(value != raw);
                value
            }
        };
        Ok((path.clone(), value))
    }

    /// The new path of a row that is absent before this block and also after
    /// it. `None` means that the path cannot be derived without its value.
    ///
    /// # Errors
    ///
    /// The codes of [`Self::row`] for a path.
    pub(super) fn absent(&mut self, path: &StatePath) -> Checked<Option<StatePath>> {
        match paths::rule(path).ok_or(1619u32)? {
            Rule::Contract => self.contract_path(path).map(Some),
            Rule::Closed => Err(1620),
            Rule::Archive => Ok(None),
            Rule::Convert => match path.as_ref().split('/').next() {
                Some(CLAIM) => Ok(None),
                Some(PINS | UPLOADS) => self.counter_path(path),
                _ => Ok(Some(path.clone())),
            },
            Rule::Carry | Rule::Signed | Rule::Multisig => Ok(Some(path.clone())),
        }
    }

    /// Every account that this conversion knows, for the last look at the finished rows.
    pub(super) fn traces(&self) -> Checked<Traces> {
        let others = self.others.into_iter().flatten();
        Traces::new(self.addresses.keys().chain(others), self.ids.keys())
    }

    /// Close the conversion.
    pub(super) fn summary(mut self) -> Summary {
        self.counts.accounts = self.ids.len();
        self.counts.unlisted = self.unlisted;
        self.counts.commitment = self.digest.finalize().into();
        self.counts
    }
}

/// Whether bytes hold a text address of the predecessor, also one of an account
/// that no row of the State names. A program compares such a text with the new
/// text of the same account, and they differ.
///
/// Each word is read once, so a long value cannot make this slow.
fn literal(mut bytes: &[u8]) -> bool {
    // Enough for a policy of some forty keys. A longer address is found only if
    // the State knows its account.
    const LONGEST: usize = 4 << 10;
    while let Some(at) = bytes.windows(4).position(|part| part == b"test") {
        bytes = &bytes[at..];
        let part = &bytes[..bytes.len().min(LONGEST)];
        let text = match str::from_utf8(part) {
            Ok(text) => text,
            Err(error) => str::from_utf8(&part[..error.valid_up_to()]).unwrap_or_default(),
        };
        let end = text.find(|c: char| !c.is_alphanumeric());
        let word = &text[..end.unwrap_or(text.len())];
        if decode_retired_literal(word, TAIRA_DISCRIMINANT).is_ok() {
            return true;
        }
        bytes = &bytes[word.len()..];
    }
    false
}

/// Every known account in the forms the predecessor wrote: its embedded value,
/// address bytes, address text, and three digests of each and of the framed ID.
pub(super) struct Traces {
    // Whether a form starts with these three bytes. Nearly every position stops here: a table of
    // two bytes would be almost full, because each account has twelve digests.
    starts: Vec<bool>,
    /// The three forms of each account itself, by length.
    forms: BTreeMap<usize, BTreeSet<Vec<u8>>>,
    /// The digests of each account.
    digests: BTreeSet<Vec<u8>>,
}

impl Traces {
    fn new<'c>(
        literals: impl Iterator<Item = &'c String>,
        seen: impl Iterator<Item = &'c AccountController>,
    ) -> Checked<Self> {
        let mut traces = Self {
            starts: vec![false; 1 << 24],
            forms: BTreeMap::new(),
            digests: BTreeSet::new(),
        };
        for literal in literals {
            traces.add(&controller(literal)?)?;
        }
        for controller in seen {
            traces.add(controller)?;
        }
        Ok(traces)
    }

    fn add(&mut self, controller: &AccountController) -> Checked<()> {
        let bytes = predecessor_id_bytes(controller).map_err(|_| 1613u32)?;
        let literal = retired_literal(&bytes, TAIRA_DISCRIMINANT).map_err(|_| 1613u32)?;
        let embedded = norito::codec::Encode::encode(controller);
        let framed = framed_id(controller)?;
        // The framed ID holds the embedded value, so only its digests are forms of their own.
        let hidden: [&[u8]; 4] = [&framed, &embedded, &bytes, literal.as_bytes()];
        for hidden in hidden {
            for digest in [
                Hash::new(hidden).as_ref().to_vec(),
                sha256(hidden).to_vec(),
                blake3_256(hidden).to_vec(),
            ] {
                self.mark(&digest)?;
                self.digests.insert(digest);
            }
        }
        for form in [embedded, bytes, literal.into_bytes()] {
            self.mark(&form)?;
            self.forms.entry(form.len()).or_default().insert(form);
        }
        Ok(())
    }

    fn mark(&mut self, form: &[u8]) -> Checked<()> {
        self.starts[Self::start(form).ok_or(1613u32)?] = true;
        Ok(())
    }

    fn start(bytes: &[u8]) -> Option<usize> {
        let [a, b, c] = *bytes.first_chunk::<3>()?;
        usize::try_from(u32::from_be_bytes([0, a, b, c])).ok()
    }

    /// Whether a finished row still holds an account in a predecessor form, so that its rule is
    /// wrong.
    ///
    /// In a native row only the account itself counts, not a digest. The typed rules make every
    /// digest of an account again, and `inventory` compares those rows with a rule of its own. A
    /// digest that is left is a value that somebody chose or computed, and it must not stop the
    /// conversion. In the storage of a contract a digest counts: the program can compare it, so
    /// its row goes on byte for byte.
    ///
    /// Retained multisig occurrences have their own custody. Those rows and the signed
    /// certificates are the only native ones that may still hold an account.
    pub(super) fn holds(&self, path: &StatePath, value: Option<&[u8]>) -> bool {
        let native = matches!(paths::rule(path), Some(Rule::Convert | Rule::Carry));
        self.look(path, value, !native)
    }

    /// [`Self::holds`] with the digests in every row. In a test and in a captured State a hit is
    /// a mistake of a rule, or [`chosen`] does not name a place that a caller can choose.
    #[cfg(test)]
    pub(super) fn mentions(&self, path: &StatePath, value: Option<&[u8]>) -> bool {
        self.look(path, value, true)
    }

    fn look(&self, path: &StatePath, value: Option<&[u8]>, digests: bool) -> bool {
        let rule = paths::rule(path);
        if matches!(rule, Some(Rule::Signed | Rule::Multisig)) {
            return false;
        }
        let program = rule == Some(Rule::Contract);
        let old = |bytes: &[u8]| self.found(bytes, digests) || program && literal(bytes);
        let (text, value) = chosen::rest(path, value);
        old(text.as_bytes())
            || text
                .split(['/', '_'])
                .filter_map(|part| hex::decode(part).ok())
                .any(|part| old(&part))
            || value.is_some_and(|value| old(&value))
    }

    fn found(&self, bytes: &[u8], digests: bool) -> bool {
        (0..bytes.len()).any(|at| {
            let tail = &bytes[at..];
            let known = |forms: &BTreeSet<Vec<u8>>, length: usize| {
                tail.get(..length).is_some_and(|form| forms.contains(form))
            };
            Self::start(tail).is_some_and(|start| self.starts[start])
                && (digests && known(&self.digests, Hash::LENGTH)
                    || self
                        .forms
                        .iter()
                        .any(|(length, forms)| known(forms, *length)))
        })
    }
}

#[cfg(test)]
#[path = "state_rows/tests.rs"]
mod tests;
