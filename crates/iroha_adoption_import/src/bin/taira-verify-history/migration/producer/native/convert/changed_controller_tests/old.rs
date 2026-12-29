//! What the old release, 5434cdcc41, writes when a proposal is closed, when an account gets
//! another controller, and when an account is registered or removed. Every step names its
//! source: M is `smartcontracts/isi/multisig.rs`, R is
//! `smartcontracts/isi/account.rs`, S is `sns.rs` and P is
//! `smartcontracts/isi/domain/asset_alias_scope.rs`, all in `iroha_core/src` of that release.
//!
//! The model stops where the old release would refuse the act, and where an account has something
//! that the model does not move.
use super::{
    super::super::{
        TAIRA_DISCRIMINANT,
        reconstruct::{self, Parts},
    },
    borrowed,
};
use iroha_adoption_import::{
    decode_retired_literal, predecessor::predecessor_id_bytes, retired_controller, retired_literal,
};
use iroha_crypto::{Hash, HashOf};
use iroha_data_model::{
    NetworkId,
    account::{
        AccountController, recovery::AccountRecoveryStatus, rekey::AccountRekeyTransitionProvenance,
    },
    sns::{
        ACCOUNT_ALIAS_SUFFIX_ID, ControllerType, NameAuctionStateV1, NameSelectorV1, NameStatus,
        record_storage_key,
    },
    sumeragi_finality::pq::TAIRA_NETWORK_ID_V1,
};
use iroha_model_base::{domain::DomainId, metadata::Metadata, state_path::StatePath};
use norito::{
    core::WireLayout,
    derive::{JsonDeserialize, JsonSerialize},
    json::{self, Map, Value},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    num::{NonZeroU16, NonZeroU64},
};

/// The tables that an act reads or changes. [`World::replace`] stops if another table names the
/// account that the old release would change too.
const TABLES: [&str; 14] = [
    "accounts",
    "account_aliases",
    "account_rekey_records",
    "account_recovery_policies",
    "account_recovery_requests",
    "account_permissions",
    "roles",
    "account_roles",
    "assets",
    "asset_metadata",
    "domains",
    "asset_definitions",
    "provider_owners",
    "tx_sequences",
];
/// Tables that the old release changes too (M 794 to 802 and 988 to 998). They stay as text,
/// because the conversion compares the exact text of a proposal. A tested account may stand in
/// [`TOUCHED`] only.
const ELSEWHERE: [&str; 13] = [
    "bond_entitlements",
    "bonds",
    "citizens",
    "content_bundles",
    "governance_locks",
    "governance_proposals",
    "governance_slashes",
    "nfts",
    "oracle_feeds",
    "oracle_history",
    "oracle_provider_stats",
    "repo_agreements",
    "triggers",
];
/// Every change of an account ID goes through each row of these tables with `get_mut` (M 1454 to
/// 1500). In the last block that leaves an undo row for each of them, also for a row that stays
/// as it is (`record_touch` in `crates/mv/src/storage.rs`).
///
/// The old release does the same to the validators (M 1303 to 1316). Their table is outside the
/// World and not in this model.
const TOUCHED: [&str; 2] = ["citizens", "governance_proposals"];
/// The table of the contract storage.
pub(super) const STORAGE: &str = "smart_contract_state";
const ACCOUNT: &str = "multisig/account/";
const SIGNATORY: &str = "multisig/signatory/";
const PROPOSAL: &str = "multisig/proposal/";
const TERMINAL: &str = "multisig/proposal-terminal/";
/// `DEFAULT_MULTISIG_TTL_MS`: a changed policy gets it (M 1270).
pub(super) const STANDARD_LIMIT: NonZeroU64 = NonZeroU64::new(3_600_000).unwrap();

pub(super) type Rows = BTreeMap<StatePath, Vec<u8>>;

/// The contract storage in the text of a State.
#[derive(Clone, JsonDeserialize, JsonSerialize)]
pub(super) struct Storage {
    pub(super) revert: BTreeMap<StatePath, Option<Before>>,
    pub(super) blocks: Rows,
}
#[derive(Clone, JsonDeserialize, JsonSerialize)]
pub(super) struct Before {
    pub(super) value: Vec<u8>,
}

/// The block and the transaction of an act.
#[derive(Clone, Copy)]
pub(super) struct Act {
    pub(super) time: u64,
    pub(super) height: u64,
    pub(super) entry: Hash,
}

/// How a proposal ended, as the old release writes it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Closed {
    Finalized,
    Canceled,
    /// With the outcome of a late approval, or without one.
    Expired {
        late_approval: bool,
    },
}

#[derive(Clone)]
pub(super) struct World {
    tables: BTreeMap<&'static str, Value>,
    /// The text of [`ELSEWHERE`].
    elsewhere: BTreeMap<&'static str, String>,
    pub(super) storage: Storage,
    /// Whether an account got another ID.
    rekeyed: bool,
}

// ---- the old account ID ----

/// The account as the tables name it.
pub(super) fn literal(who: &AccountController) -> String {
    retired_literal(&predecessor_id_bytes(who).unwrap(), TAIRA_DISCRIMINANT).unwrap()
}

pub(super) fn controller(literal: &str) -> AccountController {
    retired_controller(&decode_retired_literal(literal, TAIRA_DISCRIMINANT).unwrap()).unwrap()
}

/// The account as the binary rows hold it: its complete controller.
fn embedded(who: &AccountController) -> Vec<u8> {
    norito::codec::Encode::encode(who)
}

fn mark(who: &AccountController) -> Hash {
    Hash::new(embedded(who))
}

pub(super) fn signers(who: &AccountController) -> Vec<AccountController> {
    who.multisig_policy().map_or_else(Vec::new, |policy| {
        policy
            .members()
            .iter()
            .map(|member| AccountController::single(member.public_key().clone()))
            .collect()
    })
}

/// `multisig_role_for`, M 404 to 423.
pub(super) fn role_in(home: Option<&DomainId>, who: &AccountController) -> String {
    let text = literal(who);
    let name = if text.len() <= 128 {
        text
    } else {
        mark(who).to_string()
    };
    let home = home.map_or_else(|| "domainless".to_owned(), ToString::to_string);
    format!("MULTISIG_SIGNATORY/{home}/{name}")
}

/// The role without a home domain. No account of the captured State has one.
pub(super) fn role(who: &AccountController) -> String {
    role_in(None, who)
}

// ---- the old binary rows ----

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::account::model::AccountId")]
struct Embedded(AccountController);

impl norito::SerializePayload for Embedded {
    fn serialize(&self, w: &mut norito::core::Encoder<'_>) -> Result<(), norito::Error> {
        norito::SerializePayload::serialize(&self.0, w)
    }
}

#[derive(norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_executor_data_model::isi::multisig::MultisigSpec")]
struct Spec {
    signatories: BTreeMap<AccountController, u8>,
    quorum: NonZeroU16,
    transaction_ttl_ms: NonZeroU64,
}

#[derive(norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_executor_data_model::isi::multisig::MultisigAccountState")]
struct Registration {
    account_id: AccountController,
    home_domain: Option<DomainId>,
    spec: Spec,
}

/// One registration of the State: the account, its home domain and its time limit.
pub(super) struct Registered {
    pub(super) account: AccountController,
    pub(super) home: Option<DomainId>,
    pub(super) limit: NonZeroU64,
}

#[derive(norito::Encode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_executor_data_model::isi::multisig::MultisigProposalState")]
struct Pending;
#[derive(norito::Encode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_executor_data_model::isi::multisig::MultisigProposalTerminalState")]
struct Terminal;
#[derive(norito::Encode, norito::NoritoSchema)]
#[norito_schema(
    name = "iroha_executor_data_model::isi::multisig::MultisigProposalTerminalExecutionStateV1"
)]
struct Execution;
#[derive(norito::Encode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_executor_data_model::isi::multisig::MultisigApprovalOutcomeV1")]
struct Outcome;

#[derive(norito::codec::Encode, norito::codec::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::sns::NameControllerV1")]
struct NameController {
    controller_type: ControllerType,
    account_address: Option<Vec<u8>>,
    resolver_template_id: Option<String>,
    payload: Metadata,
}

#[derive(norito::codec::Encode, norito::codec::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::sns::NameRecordV1")]
struct Lease {
    selector: NameSelectorV1,
    name_hash: [u8; 32],
    owner: AccountController,
    ownership_generation: u64,
    controllers: Vec<NameController>,
    status: NameStatus,
    pricing_class: u8,
    registered_at_ms: u64,
    expires_at_ms: u64,
    grace_expires_at_ms: u64,
    redemption_expires_at_ms: u64,
    metadata: Metadata,
    auction: Option<NameAuctionStateV1>,
}

/// The proposal ID of either release: the same fields, with the complete controller of the
/// account or with the new account ID.
#[derive(norito::Encode)]
struct Occurrence<T> {
    domain: String,
    network_id: NetworkId,
    account: T,
    nonce: Nonce,
}
#[derive(norito::Encode)]
struct Nonce([u8; 32]);

pub(super) fn proposal_id<T: norito::codec::Encode>(account: T, nonce: [u8; 32]) -> Hash {
    HashOf::try_new(&Occurrence {
        domain: "iroha.multisig.proposal-occurrence.v1".to_owned(),
        network_id: network(),
        account,
        nonce: Nonce(nonce),
    })
    .map(Hash::from)
    .unwrap()
}

fn network() -> NetworkId {
    NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(
        Hash::from_marked_bytes(TAIRA_NETWORK_ID_V1).unwrap(),
    ))
}

fn pack(parts: &[&[u8]]) -> Vec<u8> {
    let _layout = norito::core::WireLayoutGuard::enter(WireLayout::Compact);
    let mut out = Vec::new();
    for part in parts {
        norito::core::write_len_header_to_vec(&mut out, u64::try_from(part.len()).unwrap());
        out.extend_from_slice(part);
    }
    out
}

fn fields<const N: usize>(mut raw: &[u8]) -> [&[u8]; N] {
    let mut fields = [&[][..]; N];
    for field in &mut fields {
        let (length, skip) =
            norito::core::read_len_from_slice_with_flags(raw, WireLayout::Compact.code()).unwrap();
        (*field, raw) = raw[skip..].split_at(length);
    }
    assert!(raw.is_empty());
    fields
}

fn wrap<T: norito::NoritoSerialize>(bare: &[u8]) -> Vec<u8> {
    norito::core::frame_bare_with_header_flags::<T>(bare, WireLayout::Compact.code()).unwrap()
}

fn unwrap<T: norito::NoritoSerialize>(row: &[u8]) -> &[u8] {
    norito::canonical_frame_payload::<T>(row, WireLayout::Compact.code()).unwrap()
}

fn plain(hash: &Hash) -> &[u8] {
    let bytes: &[u8; 32] = hash.as_ref();
    bytes
}

pub(super) fn exact<T: norito::codec::Encode + norito::codec::Decode>(raw: &[u8]) -> T {
    let row = norito::codec::decode_adaptive::<T>(raw).unwrap();
    assert_eq!(norito::codec::Encode::encode(&row), raw);
    row
}

pub(super) fn path(prefix: &str, suffix: impl std::fmt::Display) -> StatePath {
    format!("{prefix}{suffix}").parse().unwrap()
}

/// A closed or open proposal of the old rows: its old ID, its account, its nonce and the hash of
/// its instructions.
pub(super) struct Known {
    pub(super) id: Hash,
    pub(super) account: AccountController,
    pub(super) nonce: [u8; 32],
    pub(super) instructions: Hash,
}

impl Known {
    fn of(id: &[u8], owner: &[u8], nonce: &[u8], instructions: &[u8]) -> Self {
        let [id] = fields(id);
        let [nonce] = fields(nonce);
        Self {
            id: exact(id),
            account: exact(owner),
            nonce: nonce.try_into().unwrap(),
            instructions: exact(instructions),
        }
    }
}

/// The objects of a table under their keys, without its undo rows.
fn rows_of(table: &Value) -> &Map {
    table["blocks"].as_object().unwrap()
}

/// Whether a string in this value names the account, alone or together with other parts.
fn names(value: &Value, account: &str) -> bool {
    match value {
        Value::String(text) => text.contains(account),
        Value::Array(items) => items.iter().any(|item| names(item, account)),
        Value::Object(fields) => fields.values().any(|field| names(field, account)),
        _ => false,
    }
}

pub(super) fn typed<T: json::JsonSerialize>(value: &T) -> Value {
    json::to_value(value).unwrap()
}

impl World {
    pub(super) fn read(world: &Parts<'_>) -> Self {
        let table = |name: &'static str| (name, json::from_str(&world[name]).unwrap());
        Self {
            tables: TABLES.into_iter().map(table).collect(),
            elsewhere: ELSEWHERE
                .into_iter()
                .filter_map(|name| Some((name, world.get(name)?.to_string())))
                .collect(),
            storage: json::from_str(&world[STORAGE]).unwrap(),
            rekeyed: false,
        }
    }

    /// The text of every table that an act can change.
    pub(super) fn write(&self) -> BTreeMap<&'static str, String> {
        let images = |table: &Value| {
            let [revert, blocks] = ["revert", "blocks"].map(|name| json::to_json(&table[name]));
            let (revert, blocks) = (revert.unwrap(), blocks.unwrap());
            format!(r#"{{"revert":{revert},"blocks":{blocks}}}"#)
        };
        let mut texts: BTreeMap<_, _> = self
            .tables
            .iter()
            .map(|(name, table)| (*name, images(table)))
            .collect();
        let elsewhere = self.elsewhere.iter();
        texts.extend(elsewhere.map(|(name, text)| (*name, text.clone())));
        texts.insert(STORAGE, json::to_json(&self.storage).unwrap());
        texts
    }

    pub(super) fn rows(&self, table: &str) -> &Map {
        rows_of(&self.tables[table])
    }

    fn table(&mut self, table: &str) -> &mut Map {
        let table = self.tables.get_mut(table).unwrap();
        table.get_mut("blocks").unwrap().as_object_mut().unwrap()
    }

    pub(super) fn aliases(&self, who: &AccountController) -> Vec<String> {
        let old = literal(who);
        self.rows("account_aliases")
            .iter()
            .filter(|(_, owner)| owner.as_str() == Some(old.as_str()))
            .map(|(alias, _)| alias.clone())
            .collect()
    }

    /// Add a row that no act of the model makes.
    pub(super) fn put(&mut self, table: &str, key: String, row: Value) {
        assert!(self.table(table).insert(key, row).is_none());
    }

    // ---- registrations ----

    pub(super) fn registered(&self) -> Vec<Registered> {
        self.starting(ACCOUNT)
            .map(|(_, row)| {
                let row: Registration = norito::decode_from_bytes(row).unwrap();
                Registered {
                    account: row.account_id,
                    home: row.home_domain,
                    limit: row.spec.transaction_ttl_ms,
                }
            })
            .collect()
    }

    fn starting(&self, prefix: &'static str) -> impl Iterator<Item = (&StatePath, &Vec<u8>)> {
        self.storage
            .blocks
            .iter()
            .filter(move |(path, _)| path.as_ref().starts_with(prefix))
    }

    /// The registration of a policy, M 1231 to 1277 and 2531 to 2536.
    fn register(&mut self, who: &AccountController, home: Option<&DomainId>, limit: NonZeroU64) {
        let policy = who.multisig_policy().unwrap();
        let weights = policy.members().iter().map(|member| {
            let signer = AccountController::single(member.public_key().clone());
            (signer, u8::try_from(member.weight()).unwrap())
        });
        let row = Registration {
            account_id: who.clone(),
            home_domain: home.cloned(),
            spec: Spec {
                signatories: weights.collect(),
                quorum: NonZeroU16::new(policy.threshold()).unwrap(),
                transaction_ttl_ms: limit,
            },
        };
        self.storage
            .blocks
            .insert(path(ACCOUNT, mark(who)), norito::to_bytes(&row).unwrap());
    }

    /// For each signer all of its accounts, M 2562 to 2613. The old release changes only the rows
    /// of the former and the new signers. This writes all of them again, and the test with the
    /// captured State shows that this changes no other row.
    pub(super) fn index(&mut self) {
        let mut accounts = BTreeMap::<Hash, BTreeSet<Embedded>>::new();
        for registered in self.registered() {
            for signer in signers(&registered.account) {
                accounts
                    .entry(mark(&signer))
                    .or_default()
                    .insert(Embedded(registered.account.clone()));
            }
        }
        self.storage
            .blocks
            .retain(|path, _| !path.as_ref().starts_with(SIGNATORY));
        for (signer, accounts) in accounts {
            self.storage.blocks.insert(
                path(SIGNATORY, signer),
                norito::to_bytes(&accounts).unwrap(),
            );
        }
    }

    // ---- proposals ----

    /// The open proposals of an account.
    pub(super) fn open(&self, who: &AccountController) -> Vec<StatePath> {
        let prefix = format!("{PROPOSAL}{}/", mark(who));
        self.starting(PROPOSAL)
            .filter(|(path, _)| path.as_ref().starts_with(&prefix))
            .map(|(path, _)| path.clone())
            .collect()
    }

    /// Every open proposal and its account.
    pub(super) fn waiting(&self) -> Vec<(StatePath, AccountController)> {
        self.starting(PROPOSAL)
            .map(|(path, row)| {
                let [_, owner, _, _, _, _, _, _, _, _] = fields(unwrap::<Pending>(row));
                (path.clone(), exact(owner))
            })
            .collect()
    }

    pub(super) fn deadline(&self, open: &StatePath) -> u64 {
        let row = &self.storage.blocks[open];
        let [_, _, _, _, _, _, _, _, end, _] = fields(unwrap::<Pending>(row));
        exact(end)
    }

    pub(super) fn closed(&self, who: &AccountController) -> usize {
        let prefix = format!("{TERMINAL}{}/", mark(who));
        self.starting(TERMINAL)
            .filter(|(path, _)| path.as_ref().starts_with(&prefix))
            .count()
    }

    /// Every proposal of the State, open or closed.
    pub(super) fn proposals(&self) -> Vec<Known> {
        let open = self.starting(PROPOSAL).map(|(_, row)| {
            let [_, owner, nonce, id, instructions, _, _, _, _, _] = fields(unwrap::<Pending>(row));
            Known::of(id, owner, nonce, instructions)
        });
        let closed = self.starting(TERMINAL).map(|(_, row)| {
            let [owner, id, instructions, value, _, _] = fields(unwrap::<Terminal>(row));
            let [_, nonce, _, _, _, _, _, _] = fields(value);
            Known::of(id, owner, nonce, instructions)
        });
        open.chain(closed).collect()
    }

    /// `persist_multisig_proposal_terminal_state`, M 2991 to 3011, and M 2148 to 2161: two closed
    /// records, and the open row goes. A finished proposal and a late approval leave an outcome
    /// too (M 1906 to 1922 and 1957 to 1976).
    pub(super) fn close(&mut self, open: &StatePath, how: Closed, act: Act) {
        let row = self.storage.blocks.remove(open).unwrap();
        let [
            network,
            owner,
            nonce,
            id,
            instructions,
            limit,
            body,
            start,
            end,
            votes,
        ] = fields(unwrap::<Pending>(&row));
        let late = act.time >= exact::<u64>(end);
        assert_eq!(matches!(how, Closed::Expired { .. }), late, "M 1906, 3061");
        let status = match how {
            Closed::Finalized => 0_u32,
            Closed::Canceled => 1,
            Closed::Expired { .. } => 2,
        };
        let value = pack(&[network, nonce, id, limit, body, start, end, votes]);
        let terminal = pack(&[
            owner,
            id,
            instructions,
            &value,
            &status.to_le_bytes(),
            &act.time.to_le_bytes(),
        ]);
        let height = act.height.to_le_bytes();
        let entry = plain(&act.entry);
        let place = open.as_ref().strip_prefix(PROPOSAL).unwrap();
        let executed = format!("{}/{place}", act.entry);
        let mut put = |prefix: &str, suffix: &str, row: Vec<u8>| {
            let previous = self.storage.blocks.insert(path(prefix, suffix), row);
            assert!(previous.is_none());
        };
        put(TERMINAL, place, wrap::<Terminal>(&terminal));
        let execution = pack(&[&terminal, owner, &height, entry]);
        put(
            "multisig/proposal-terminal-execution/",
            &executed,
            wrap::<Execution>(&execution),
        );
        let outcome = match how {
            Closed::Finalized => 0_u32,
            Closed::Expired {
                late_approval: true,
            } => 1,
            _ => return,
        };
        let outcome = outcome.to_le_bytes();
        let row = pack(&[owner, owner, id, instructions, &outcome, &height, entry]);
        put(
            "multisig/approval-outcome/",
            &executed,
            wrap::<Outcome>(&row),
        );
    }

    /// `invalidate_outstanding_proposals`, M 3039 to 3088. It returns the IDs that a recovery
    /// keeps in its request (R 824 to 833).
    pub(super) fn invalidate(&mut self, who: &AccountController, act: Act) -> Vec<[u8; 32]> {
        let mut closed = Vec::new();
        for open in self.open(who) {
            let how = if act.time >= self.deadline(&open) {
                Closed::Expired {
                    late_approval: false,
                }
            } else {
                Closed::Canceled
            };
            let id: Hash = open.as_ref().rsplit('/').next().unwrap().parse().unwrap();
            closed.push(plain(&id).try_into().unwrap());
            self.close(&open, how, act);
        }
        closed
    }

    // ---- another controller ----

    /// `replace_account_controller`, M 1025 to 1113, with `rekey_account_id`, M 478 to 1024. A
    /// single key may become a multisig account and the other way round.
    pub(super) fn replace(&mut self, former: &AccountController, next: &AccountController) {
        let [old, new] = [former, next].map(literal);
        assert!(self.open(former).is_empty(), "M 1034: a proposal is open");
        assert!(
            !self.rows("accounts").contains_key(&new),
            "M 1061: it exists"
        );
        for record in self.rows("account_rekey_records").values() {
            let retired = names(&record["previous_account_ids"], &new);
            assert!(!retired, "M 590: a former ID never comes back");
        }
        let taken = self.rows("roles").contains_key(&role(next));
        assert!(!taken, "M 737: the role of the new ID exists");
        let mut registered = self.registered().into_iter();
        let homeless = registered.all(|row| row.account != *former || row.home.is_none());
        assert!(homeless, "a home domain is not in this part of the model");
        for (name, text) in &mut self.elsewhere {
            // M 1454 to 1500. The author of a proposal stands in one member.
            match *name {
                "citizens" => *text = text.replace(&format!("\"{old}\""), &format!("\"{new}\"")),
                "governance_proposals" => {
                    let author = |id: &str| format!(r#""proposer":"{id}""#);
                    *text = text.replace(&author(&old), &author(&new));
                }
                _ => {}
            }
            assert!(!text.contains(&old), "{name} is not in this model");
        }
        self.rekeyed = true;
        // M 491 to 506.
        for bucket in self.rows("assets").keys() {
            let mut parts = bucket.split('#');
            let definition = parts.next().unwrap();
            if parts.next() == Some(old.as_str()) {
                let policy = format!("asset_uid_enrollment_v1/{}/", Hash::new(definition));
                let mut paths = self.storage.blocks.keys();
                let enrolled = paths.any(|path| path.as_ref().starts_with(&policy));
                assert!(!enrolled, "it holds an asset with a retail policy");
            }
        }
        let aliases = self.aliases(former);
        assert!(self.move_leases(former, next) >= aliases.len(), "M 682");
        self.remove_grants(&old);

        // M 811 to 859.
        let row = self.table("accounts").remove(&old).unwrap();
        self.table("accounts").insert(new.clone(), row);
        for alias in &aliases {
            self.table("account_aliases")
                .insert(alias.clone(), Value::from(new.clone()));
            let record = self.table("account_rekey_records").get_mut(alias).unwrap();
            repoint(record.as_object_mut().unwrap(), &old, next);
        }
        for name in ["tx_sequences", "account_permissions"] {
            if let Some(row) = self.table(name).remove(&old) {
                self.table(name).insert(new.clone(), row);
            }
        }

        // The role of the account and every row with it, M 735 to 747 and 860 to 888.
        let [before, after] = [former, next].map(role);
        if let Some(mut row) = self.table("roles").remove(&before) {
            let fields = row.as_object_mut().unwrap();
            fields.insert("id".to_owned(), Value::from(after.clone()));
            assert!(self.table("roles").insert(after.clone(), row).is_none());
        }
        let rename = |key: &str| {
            let (holder, name) = key.split_once('|').unwrap();
            let holder = if holder == old { new.as_str() } else { holder };
            let name = if name == before { after.as_str() } else { name };
            format!("{holder}|{name}")
        };
        rename_keys(self.table("account_roles"), rename);

        // Balances and their notes, M 748 to 764 and 889 to 931.
        for name in ["assets", "asset_metadata"] {
            rename_keys(self.table(name), |key| {
                let parts = key
                    .split('#')
                    .map(|part| if part == old { new.as_str() } else { part });
                parts.collect::<Vec<_>>().join("#")
            });
        }
        // M 946 to 987.
        for name in ["domains", "asset_definitions"] {
            for row in self.table(name).values_mut() {
                let owner = row.get_mut("owned_by").unwrap();
                if owner.as_str() == Some(old.as_str()) {
                    *owner = Value::from(new.clone());
                }
            }
        }
        for owner in self.table("provider_owners").values_mut() {
            if owner.as_str() == Some(old.as_str()) {
                *owner = Value::from(new.clone());
            }
        }
        if former.multisig_policy().is_some() {
            self.reconcile(former, next);
        } else if next.multisig_policy().is_some() {
            // M 1091 to 1111: there is no former registration, so nobody loses a role.
            self.install_policy(next, STANDARD_LIMIT);
            self.index();
        }
    }

    /// M 1085 to 1111 and `reconcile_multisig_transition`, M 1147 to 1208.
    fn reconcile(&mut self, former: &AccountController, next: &AccountController) {
        let new = literal(next);
        let own = role(next);
        let registration = path(ACCOUNT, mark(former));
        self.storage.blocks.remove(&registration).unwrap();
        for signer in signers(former) {
            let known = self.rows("accounts").contains_key(&literal(&signer));
            assert!(known, "M 2228: a former signer has no account");
        }
        let ahead = signers(next);
        // M 1165 to 1179.
        for signer in signers(former) {
            if !ahead.contains(&signer) {
                let links = [
                    format!("{}|{own}", literal(&signer)),
                    format!("{new}|{}", role(&signer)),
                ];
                for link in links {
                    self.table("account_roles").remove(&link);
                }
            }
        }
        if ahead.is_empty() {
            // M 1180 to 1190 and 1209 to 1217.
            self.table("account_roles").remove(&format!("{new}|{own}"));
            let details = self.table("accounts").get_mut(&new).unwrap();
            let notes = details.get_mut("metadata").unwrap();
            let notes = notes.as_object_mut().unwrap();
            for note in ["multisig/spec", "iroha:multisig_home_domain"] {
                notes.remove(note).unwrap();
            }
        } else {
            self.install_policy(next, STANDARD_LIMIT);
        }
        self.index();
    }

    /// `MultisigRegister` for an account that does not exist, M 1659 to 1755.
    pub(super) fn open_multisig(
        &mut self,
        who: &AccountController,
        home: Option<&DomainId>,
        limit: NonZeroU64,
    ) {
        self.open_account(who);
        self.install(who, home, limit);
        self.index();
    }

    /// `Register<Account>` without a label, P 1283 to 1370.
    pub(super) fn open_account(&mut self, who: &AccountController) {
        self.put("accounts", literal(who), opened(Map::new()));
    }

    /// `Unregister<Account>`, P 1442 to 2255. The registration, the index of the signers, the
    /// roles and the leases stay. The model stops if the account has money or property.
    pub(super) fn remove(&mut self, who: &AccountController) {
        let old = literal(who);
        for (name, text) in &self.elsewhere {
            assert!(!text.contains(&old), "{name} is not in this model");
        }
        for name in ["domains", "asset_definitions", "provider_owners"] {
            let mut rows = self.rows(name).values();
            assert!(!rows.any(|row| names(row, &old)), "{name}");
        }
        for name in ["assets", "asset_metadata"] {
            let mut rows = self.rows(name).keys();
            assert!(!rows.any(|bucket| bucket.contains(&old)), "{name}");
        }
        self.remove_grants(&old);
        for name in ["account_permissions", "tx_sequences"] {
            self.table(name).remove(&old);
        }
        let own = format!("{old}|");
        self.table("account_roles")
            .retain(|link, _| !link.starts_with(&own));
        for alias in self.aliases(who) {
            let guarded = self.rows("account_recovery_policies").contains_key(&alias);
            assert!(!guarded, "P 1664: a recovery policy needs this alias");
            for name in ["account_aliases", "account_rekey_records"] {
                self.table(name).remove(&alias).unwrap();
            }
        }
        self.table("accounts").remove(&old).unwrap();
    }

    /// The same without a home domain.
    pub(super) fn install_policy(&mut self, who: &AccountController, limit: NonZeroU64) {
        self.install(who, None, limit);
    }

    /// The accounts of new signers (M 2244 to 2286), the registration, the two notes of the
    /// account (M 2510 to 2536) and the roles (M 2383 to 2467). The owner of the home domain
    /// gets each of these roles too.
    fn install(&mut self, who: &AccountController, home: Option<&DomainId>, limit: NonZeroU64) {
        let policy = who.multisig_policy().unwrap().clone();
        let account = literal(who);
        let owner = home.map_or_else(
            || account.clone(),
            |home| {
                let id = typed(home);
                let mut domains = self.rows("domains").values();
                let domain = domains.find(|domain| domain["id"] == id).unwrap();
                domain["owned_by"].as_str().unwrap().to_owned()
            },
        );
        for signer in signers(who) {
            self.table("accounts")
                .entry(literal(&signer))
                .or_insert_with(|| {
                    let made = ("iroha:created_via".to_owned(), Value::from("multisig"));
                    opened(Map::from([made]))
                });
        }
        self.register(who, home, limit);
        let weights = policy.members().iter().map(|member| {
            let signer = AccountController::single(member.public_key().clone());
            (literal(&signer), typed(&member.weight()))
        });
        let spec = Map::from([
            ("quorum".to_owned(), typed(&policy.threshold())),
            ("signatories".to_owned(), Value::Object(weights.collect())),
            ("transaction_ttl_ms".to_owned(), typed(&limit)),
        ]);
        let details = self.table("accounts").get_mut(&account).unwrap();
        let notes = details.get_mut("metadata").unwrap();
        let notes = notes.as_object_mut().unwrap();
        notes.insert("multisig/spec".to_owned(), Value::from(spec));
        let note = home.map_or(Value::Null, typed);
        notes.insert("iroha:multisig_home_domain".to_owned(), note);
        let own = role_in(home, who);
        for signer in signers(who) {
            let (name, theirs) = (literal(&signer), role_in(home, &signer));
            for link in [
                format!("{owner}|{own}"),
                format!("{owner}|{theirs}"),
                format!("{account}|{own}"),
                format!("{name}|{theirs}"),
                format!("{account}|{theirs}"),
                format!("{name}|{own}"),
            ] {
                self.table("account_roles").insert(link, Value::Null);
            }
            self.add_role(&theirs);
        }
        self.add_role(&own);
    }

    pub(super) fn add_role(&mut self, name: &str) {
        self.table("roles")
            .entry(name.to_owned())
            .or_insert_with(|| {
                Value::from(Map::from([
                    ("id".to_owned(), Value::from(name)),
                    ("permissions".to_owned(), Value::Array(Vec::new())),
                ]))
            });
    }

    /// Every lease of the account names the new one, and its owner generation goes up by one:
    /// M 668 to 699 and 827 to 832, S 1303 to 1420.
    fn move_leases(&mut self, former: &AccountController, next: &AccountController) -> usize {
        let [old, new] = [former, next].map(|who| predecessor_id_bytes(who).unwrap());
        let prefix = format!("sns/records/{ACCOUNT_ALIAS_SUFFIX_ID}/");
        let mut moved = 0;
        for (path, row) in &mut self.storage.blocks {
            if !path.as_ref().starts_with(&prefix) {
                continue;
            }
            let mut lease: Lease = exact(row);
            if lease.owner != *former {
                continue;
            }
            assert!(matches!(lease.status, NameStatus::Active), "S 1330");
            lease.owner = next.clone();
            lease.ownership_generation += 1;
            let entries = lease.controllers.iter_mut();
            let mut own = entries.filter(|entry| entry.account_address.as_ref() == Some(&old));
            own.next().unwrap().account_address = Some(new.clone());
            assert!(own.next().is_none(), "one entry of the owner");
            *row = norito::codec::Encode::encode(&lease);
            moved += 1;
        }
        moved
    }

    /// Every grant that names the former account goes, M 807 and P 733 to 910. The old release
    /// does not look into `CanReadStateScope`.
    fn remove_grants(&mut self, old: &str) {
        let stays = |grant: &Value| {
            grant["name"].as_str() == Some("CanReadStateScope") || !names(grant, old)
        };
        self.table("account_permissions").retain(|_, grants| {
            let grants = grants.as_array_mut().unwrap();
            grants.retain(stays);
            !grants.is_empty()
        });
        for role in self.table("roles").values_mut() {
            let grants = role.get_mut("permissions").unwrap();
            grants.as_array_mut().unwrap().retain(stays);
        }
    }

    /// `FinalizeAccountRecovery`, R 771 to 868. It returns the former and the new controller.
    pub(super) fn recover(&mut self, alias: &str, act: Act) -> [AccountController; 2] {
        let mut request = self.rows("account_recovery_requests")[alias].clone();
        let former = request["active_account_id_at_proposal"].as_str().unwrap();
        assert_eq!(self.rows("account_aliases")[alias].as_str(), Some(former));
        assert_eq!(request["status"], typed(&AccountRecoveryStatus::Pending));
        assert!(act.time >= request["execute_after_ms"].as_u64().unwrap());
        let policy = &self.rows("account_recovery_policies")[alias];
        let votes = request["approvals"].as_array().unwrap();
        let weight: u64 = policy["guardians"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|guardian| votes.contains(&guardian["account"]))
            .map(|guardian| guardian["weight"].as_u64().unwrap())
            .sum();
        assert!(weight >= policy["quorum"].as_u64().unwrap());
        let former = controller(former);
        let next: AccountController =
            json::from_value(request["proposed_controller"].clone()).unwrap();

        let closed = self.invalidate(&former, act);
        self.replace(&former, &next);
        let fields = request.as_object_mut().unwrap();
        fields.insert(
            "invalidated_multisig_proposal_ids".to_owned(),
            typed(&closed),
        );
        fields.insert(
            "status".to_owned(),
            typed(&AccountRecoveryStatus::Finalized),
        );
        self.table("account_recovery_requests")
            .insert(alias.to_owned(), request);
        [former, next]
    }

    // ---- rows for a small State ----

    /// An open proposal that nobody has approved.
    pub(super) fn propose(&mut self, who: &AccountController, nonce: u8, end: u64) -> StatePath {
        let id = proposal_id(who.clone(), [nonce; 32]);
        let body = [1, nonce];
        let row = pack(&[
            network().as_bytes(),
            &embedded(who),
            &pack(&[&[nonce; 32]]),
            &pack(&[plain(&id)]),
            plain(&Hash::new(body)),
            &[0],
            &body,
            &1_u64.to_le_bytes(),
            &end.to_le_bytes(),
            &[0; 8],
        ]);
        let open = path(PROPOSAL, format!("{}/{id}", mark(who)));
        self.storage
            .blocks
            .insert(open.clone(), wrap::<Pending>(&row));
        open
    }

    pub(super) fn lease(&mut self, label: &str, who: &AccountController) {
        let selector = NameSelectorV1::new(ACCOUNT_ALIAS_SUFFIX_ID, label).unwrap();
        let lease = Lease {
            name_hash: selector.name_hash(),
            selector,
            owner: who.clone(),
            ownership_generation: 4,
            controllers: vec![NameController {
                controller_type: ControllerType::Account,
                account_address: Some(predecessor_id_bytes(who).unwrap()),
                resolver_template_id: None,
                payload: Metadata::default(),
            }],
            status: NameStatus::Active,
            pricing_class: 1,
            registered_at_ms: 10,
            expires_at_ms: 20,
            grace_expires_at_ms: 30,
            redemption_expires_at_ms: 40,
            metadata: Metadata::default(),
            auction: None,
        };
        self.storage.blocks.insert(
            record_storage_key(&lease.selector),
            norito::codec::Encode::encode(&lease),
        );
    }

    /// The leases of an account and their owner generations.
    pub(super) fn leases(&self, who: &AccountController) -> BTreeMap<StatePath, u64> {
        let prefix = format!("sns/records/{ACCOUNT_ALIAS_SUFFIX_ID}/");
        self.storage
            .blocks
            .iter()
            .filter(|(path, _)| path.as_ref().starts_with(&prefix))
            .map(|(path, row)| (path, exact::<Lease>(row)))
            .filter(|(_, lease)| lease.owner == *who)
            .map(|(path, lease)| (path.clone(), lease.ownership_generation))
            .collect()
    }

    /// Leave the undo rows of the acts since `before`, as if the last block had them all: one for
    /// each row that differs, and one for each row of [`TOUCHED`]. An undo row that is there
    /// already is older and stays.
    pub(super) fn written_by_the_last_block(&mut self, before: &Self) {
        let earlier = changed(&before.storage.blocks, &self.storage.blocks);
        for (path, value) in earlier {
            let undo = self.storage.revert.entry(path);
            undo.or_insert_with(|| value.map(|value| Before { value }));
        }
        for (name, table) in &mut self.tables {
            let earlier = changed(before.rows(name), rows_of(table));
            let undo = table.get_mut("revert").unwrap().as_object_mut().unwrap();
            for (key, row) in earlier {
                let row = row.map(|row| Value::from(Map::from([("value".to_owned(), row)])));
                undo.entry(key)
                    .or_insert_with(|| row.unwrap_or(Value::Null));
            }
        }
        for (name, text) in &mut self.elsewhere {
            if self.rekeyed && TOUCHED.contains(name) {
                *text = touched(&before.elsewhere[name], text);
            }
        }
    }
}

/// The row of a new account.
fn opened(notes: Map) -> Value {
    Value::from(Map::from([
        ("metadata".to_owned(), Value::from(notes)),
        ("label".to_owned(), Value::Null),
        ("uaid".to_owned(), Value::Null),
        ("opaque_ids".to_owned(), Value::Array(Vec::new())),
    ]))
}

/// The rows that differ, each with its former value.
fn changed<K: Ord + Clone, V: PartialEq + Clone>(
    was: &BTreeMap<K, V>,
    is: &BTreeMap<K, V>,
) -> Vec<(K, Option<V>)> {
    let new = is.keys().filter(|key| !was.contains_key(*key));
    was.keys()
        .chain(new)
        .filter(|key| was.get(*key) != is.get(*key))
        .map(|key| (key.clone(), was.get(key).cloned()))
        .collect()
}

/// The table `is` with an undo row for every row of `was` and of its own. Each row keeps its
/// exact text.
fn touched(was: &str, is: &str) -> String {
    let images = |table| reconstruct::parts(table).unwrap();
    let (was, is) = (images(was), images(is));
    assert_eq!(was["revert"], "{}");
    let blocks = borrowed(&is, "blocks");
    let (earlier, now) = (images(borrowed(&was, "blocks")), images(blocks));
    let new = now.keys().filter(|key| !earlier.contains_key(*key));
    let rows: Vec<_> = earlier
        .iter()
        .map(|(key, row)| format!(r#""{key}":{{"value":{row}}}"#))
        .chain(new.map(|key| format!(r#""{key}":null"#)))
        .collect();
    let undo = rows.join(",");
    format!(r#"{{"revert":{{{undo}}},"blocks":{blocks}}}"#)
}

/// `AccountRekeyRecord::repoint_for_account_id_rekey` of the old release (`rekey.rs` 361 to 389)
/// and M 703 to 734: the former account ends the history.
fn repoint(record: &mut Map, old: &str, next: &AccountController) {
    let push = |record: &mut Map, field: &str, value: Value| {
        let list = record.get_mut(field).unwrap();
        list.as_array_mut().unwrap().push(value);
    };
    push(record, "previous_account_ids", Value::from(old));
    push(
        record,
        "transition_provenance",
        typed(&AccountRekeyTransitionProvenance::AccountIdRekey),
    );
    let signer = typed(&next.single_signatory().cloned());
    let previous = record.insert("active_signatory".to_owned(), signer);
    if let Some(key @ Value::String(_)) = previous {
        push(record, "previous_signatories", key);
    }
    let id = Value::from(literal(next));
    record.insert("active_account_id".to_owned(), id);
}

fn rename_keys(table: &mut Map, rename: impl Fn(&str) -> String) {
    let count = table.len();
    let rows = std::mem::take(table);
    table.extend(rows.into_iter().map(|(key, row)| (rename(&key), row)));
    assert_eq!(table.len(), count, "two rows get one key");
}
