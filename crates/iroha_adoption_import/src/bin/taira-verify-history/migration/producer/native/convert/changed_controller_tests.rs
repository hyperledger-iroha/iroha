//! Does the conversion carry an account that got another controller in the old network, and every
//! proposal that it closed before? And what does it do with a new or a removed multisig account?
//!
//! The acts are transactions of the old release. [`old`] writes the rows that they leave, and
//! names the source of every step. The tests that always run use a small State, with each
//! converter that reads such a row, in the order of the conversion, and the comparison by other
//! code. The ignored tests put the same acts into the captured State of the original network and
//! run the whole conversion. That includes the reader of the node, which opens the converted
//! World with its own rules.
//!
//! Both kinds check the result, not only that nothing refuses.
//!
//! Every converted State also passes the second derivation of `commission`, on which the four
//! validators rely. The digests at the end of this file come from a Python model of it, which
//! shares no code with this crate.

use super::{
    super::{
        TAIRA_DISCRIMINANT, asset_state,
        contracts::carry,
        genesis_escrow_seed,
        inventory::{self, fixture::Pair},
        owners,
        reconstruct::{self, Parts},
    },
    Accepted, ChainDiscriminantGuard, Converted, SNAPSHOT, Seat, Source, accepted_on_file,
    assemble,
};
use crate::migration::{commission, digest, publish};
use iroha_core::{
    runtime::lifecycle_activation::taira_migration::{Request, SourceCut},
    smartcontracts::isi::multisig::{
        TairaReservationCommitment, measure_taira_reservations, taira_reservation_rows,
    },
    state::taira_successor::encoding,
};
use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair, PublicKey};
use iroha_data_model::{
    Registrable,
    account::{
        AccountController, AccountDetails, AccountId, MultisigMember, MultisigPolicy,
        protocol_domains::LOCALNET_GAS_CUSTODY,
        recovery::{AccountRecoveryPolicy, AccountRecoveryRequest, RecoveryGuardian},
        rekey::{AccountAlias, AccountRekeyTransitionProvenance},
    },
    asset::{AssetBalancePolicy, AssetDefinition, AssetDefinitionId},
    domain::Domain,
    nexus::{
        FeeSponsorBeneficiaryEpochBudgetWindow, FeeSponsorBudgetCounter,
        FeeSponsorBudgetCounterKey, FeeSponsorBudgetWindow, FeeSponsorProgram, FeeSponsorProgramId,
    },
    sns::NameRecordV1,
    sorafs::capacity::ProviderId,
};
use iroha_model_base::{domain::DomainId, metadata::Metadata, state_path::StatePath};
use norito::json::{self, JsonKeyCodec, Map, Value};
use old::{Act, Closed, STANDARD_LIMIT, STORAGE, Storage, World, literal, role, typed};
use sha2::{Digest as _, Sha256};
use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    env, fs,
    num::NonZeroU64,
    ops::Range,
    path::{Path, PathBuf},
    str,
};

#[path = "changed_controller_tests/old.rs"]
mod old;

// ---- accounts ----

fn key(seed: u8) -> PublicKey {
    KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519)
        .public_key()
        .clone()
}

/// Two published test keys, RFC 8032, section 7.1. No account of the network has one of them.
fn test_key(number: usize) -> PublicKey {
    let key = [
        "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a",
        "3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c",
    ][number];
    PublicKey::from_hex(Algorithm::Ed25519, key).unwrap()
}

fn single(seed: u8) -> AccountController {
    AccountController::single(key(seed))
}

fn shared(threshold: u16, members: &[u8]) -> AccountController {
    let members = members
        .iter()
        .map(|seed| MultisigMember::new(key(*seed), 1).unwrap());
    AccountController::multisig(MultisigPolicy::new(threshold, members.collect()).unwrap())
}

fn new_id(who: &AccountController) -> AccountId {
    who.account_id().unwrap()
}

/// The account as the converted tables name it.
fn new_literal(who: &AccountController) -> String {
    new_id(who).to_string()
}

/// The first signer goes, and another one comes.
fn other_signer(who: &AccountController) -> AccountController {
    let policy = who.multisig_policy().unwrap();
    let mut members = policy.members()[1..].to_vec();
    members.push(MultisigMember::new(test_key(0), 1).unwrap());
    let weight = members.iter().map(MultisigMember::weight).sum();
    let threshold = policy.threshold().min(weight);
    AccountController::multisig(MultisigPolicy::new(threshold, members).unwrap())
}

/// The same signers with another quorum. One signer of weight 1 has only one quorum, so another
/// signer comes.
fn other_quorum(who: &AccountController) -> AccountController {
    let policy = who.multisig_policy().unwrap();
    let mut members = policy.members().to_vec();
    let threshold = if policy.total_weight() == 1 {
        members.push(MultisigMember::new(test_key(0), 1).unwrap());
        2
    } else if policy.threshold() == 1 {
        2
    } else {
        policy.threshold() - 1
    };
    AccountController::multisig(MultisigPolicy::new(threshold, members).unwrap())
}

// ---- what a converted State must hold ----

// The registration of this release. The policy lives only in the table of the controllers.
#[derive(norito::Encode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_executor_data_model::isi::multisig::MultisigAccountState")]
struct Registration {
    account_id: AccountId,
    home_domain: Option<DomainId>,
    transaction_ttl_ms: NonZeroU64,
}

/// The World of a converted State.
struct Target<'a> {
    world: Parts<'a>,
    storage: Storage,
}

/// Rows and digest of the registry, and the reserved proposals.
type Measured = ((u32, [u8; 32]), TairaReservationCommitment);

impl<'a> Target<'a> {
    fn read(world: Parts<'a>) -> Self {
        let storage = json::from_str(&world[STORAGE]).unwrap();
        Self { world, storage }
    }

    fn rows(&self, table: &str) -> Map {
        let table: Value = json::from_str(&self.world[table]).unwrap();
        table["blocks"].as_object().unwrap().clone()
    }

    /// A table as it was before block A.
    fn rows_before(&self, table: &str) -> Map {
        let mut rows = self.rows(table);
        let table: Value = json::from_str(&self.world[table]).unwrap();
        for (key, undo) in table["revert"].as_object().unwrap() {
            match undo {
                Value::Null => rows.remove(key),
                row => rows.insert(key.clone(), row["value"].clone()),
            };
        }
        rows
    }

    /// Derive every multisig row again, from the rows of the old release and the published rule
    /// for account IDs. The converted State must have exactly these.
    fn check_multisig(&self, source: &World) -> Measured {
        let place = |prefix: &str, id: &AccountId| old::path(prefix, HashOf::new(id));
        let mut registry = old::Rows::new();
        let mut accounts = BTreeMap::<AccountId, BTreeSet<AccountId>>::new();
        for registered in source.registered() {
            let account = new_id(&registered.account);
            for signer in old::signers(&registered.account) {
                accounts
                    .entry(new_id(&signer))
                    .or_default()
                    .insert(account.clone());
            }
            let path = place("multisig/account/", &account);
            let row = Registration {
                account_id: account,
                home_domain: registered.home,
                transaction_ttl_ms: registered.limit,
            };
            registry.insert(path, norito::to_bytes(&row).unwrap());
        }
        for (signer, accounts) in accounts {
            let path = place("multisig/signatory/", &signer);
            registry.insert(path, norito::to_bytes(&accounts).unwrap());
        }

        let slots: BTreeMap<_, _> = source
            .proposals()
            .iter()
            .map(|known| {
                // The path and the row of the old release agree with the rule for the old ID.
                assert_eq!(
                    old::proposal_id(known.account.clone(), known.nonce),
                    known.id
                );
                let mapped = old::proposal_id(new_id(&known.account), known.nonce);
                (known.id, (mapped, known.instructions))
            })
            .collect();
        let reserved = taira_reservation_rows(&slots).unwrap();

        let listed: Vec<Vec<String>> = registry
            .iter()
            .map(|(path, row)| vec![path.to_string(), hex::encode(row)])
            .collect();
        let sha256 = Sha256::digest(json::to_json(&listed).unwrap()).into();
        let measured = (
            (u32::try_from(registry.len()).unwrap(), sha256),
            measure_taira_reservations(&reserved).unwrap(),
        );

        let mut found = self.storage.blocks.clone();
        found.retain(|path, _| path.as_ref().starts_with("multisig/"));
        registry.extend(reserved);
        assert!(
            found == registry,
            "another multisig row than the source has"
        );
        measured
    }

    /// The derivation that runs before the four validators sign must find the same registry
    /// and the same reservations, from the text of the old contract storage.
    fn check_second_derivation(&self, source: &str, measured: &Measured) {
        let found = commission::second_multisig(source, &self.world[STORAGE])
            .unwrap_or_else(|refusal| panic!("{refusal}"));
        let (_, reserved) = measured;
        assert_eq!(
            (found.count, found.sha256),
            (reserved.count, reserved.sha256)
        );
    }

    /// The account has another ID and another controller, and nothing else of it changed.
    /// `before` is the State without the change, and `after` the one that was converted.
    fn check_account(&self, before: &World, after: &World, accounts: &[AccountController; 2]) {
        let [former, next] = accounts;
        let old = literal(former);
        let [was, is] = accounts.each_ref().map(new_literal);
        assert_ne!(was, is);
        let aliases = before.aliases(former);
        assert_eq!(after.aliases(next), aliases);

        // One account, with the same label, the same UAID and the same notes.
        let rows = self.rows("accounts");
        assert!(!rows.contains_key(&was));
        let (source, target) = (&before.rows("accounts")[&old], &rows[&is]);
        for field in ["label", "uaid", "opaque_ids"] {
            assert_eq!(source[field], target[field], "{field}");
        }
        assert_eq!(own_notes(source), own_notes(target));
        let policy = target["metadata"].as_object().unwrap().get("multisig/spec");
        assert_eq!(policy.is_some(), next.multisig_policy().is_some());

        // Only a history names the former ID, so only then its controller stays.
        let controllers = self.rows("account_controllers");
        assert_eq!(controllers[&is], typed(next));
        let kept = controllers.get(&was).cloned();
        assert_eq!(kept, (!aliases.is_empty()).then(|| typed(former)));
        let (names, histories) = (
            self.rows("account_aliases"),
            self.rows("account_rekey_records"),
        );
        for alias in &aliases {
            assert_eq!(names[alias].as_str(), Some(is.as_str()));
            let history = &histories[alias];
            assert_eq!(history["active_account_id"].as_str(), Some(is.as_str()));
            let earlier = &before.rows("account_rekey_records")[alias];
            for (field, last) in [
                ("previous_account_ids", Value::from(was.clone())),
                (
                    "transition_provenance",
                    typed(&AccountRekeyTransitionProvenance::AccountIdRekey),
                ),
            ] {
                let [earlier, now] = [earlier, history].map(|row| row[field].as_array().unwrap());
                assert_eq!(now.len(), earlier.len() + 1, "{field}");
                assert_eq!(now.last(), Some(&last), "{field}");
            }
        }

        // Every balance, every note of a balance and everything that the account owns.
        for table in ["assets", "asset_metadata"] {
            let rows = self.rows(table);
            assert_eq!(buckets(before.rows(table), &old), buckets(&rows, &is));
            assert!(buckets(&rows, &was).is_empty(), "{table}");
        }
        for table in ["domains", "asset_definitions", "provider_owners"] {
            let rows = self.rows(table);
            assert_eq!(owned(before.rows(table), &old), owned(&rows, &is));
            assert!(owned(&rows, &was).is_empty(), "{table}");
        }

        // The same roles, but the ones that stand for the signers follow the signers.
        let rows = self.rows("account_roles");
        assert!(roles(&rows, &was).is_empty());
        let mut expected = roles(before.rows("account_roles"), &old);
        let own = expected.remove(&role(former));
        for signer in old::signers(former) {
            expected.remove(&role(&signer));
        }
        expected.extend(old::signers(next).iter().map(role));
        let stays = former.multisig_policy().is_none() && own;
        if stays || next.multisig_policy().is_some() {
            expected.insert(role(next));
        }
        assert_eq!(roles(&rows, &is), expected);

        // The former ID holds no permission, and the new one holds what the old release left.
        // The comparison by other code has checked the payloads.
        let rows = self.rows("account_permissions");
        assert!(!rows.contains_key(&was));
        let left = after.rows("account_permissions").get(&literal(next));
        assert_eq!(rows.get(&is).map(permissions), left.map(permissions));

        // Every lease has the new owner, in the next generation.
        let leases = before.leases(former);
        assert!(leases.len() >= aliases.len());
        for (path, generation) in leases {
            let lease: NameRecordV1 = old::exact(&self.storage.blocks[&path]);
            assert_eq!(lease.owner, new_id(next));
            assert_eq!(lease.ownership_generation, generation + 1);
        }

        // No proposal of the former account can come back under one of its names.
        for known in before.proposals() {
            if known.account != *former {
                continue;
            }
            let mapped = old::proposal_id(new_id(former), known.nonce);
            assert_ne!(known.id, mapped);
            let [first, second] = [known.id, mapped]
                .map(|id| &self.storage.blocks[&old::path("multisig/reservation/", id)]);
            assert_eq!(first, second);
        }
    }
}

/// The notes of an account without the two that the multisig store writes.
fn own_notes(account: &Value) -> Map {
    let mut notes = account["metadata"].as_object().unwrap().clone();
    notes.retain(|name, _| name != "multisig/spec" && name != "iroha:multisig_home_domain");
    notes
}

/// Definition, scope and content of every balance of an account.
fn buckets(rows: &Map, account: &str) -> BTreeMap<String, Value> {
    rows.iter()
        .filter_map(|(name, row)| {
            let (definition, holder) = name.split_once('#').unwrap();
            let (holder, scope) = holder.split_once('#').unwrap_or((holder, ""));
            (holder == account).then(|| (format!("{definition}#{scope}"), row.clone()))
        })
        .collect()
}

/// The rows whose owner is this account.
fn owned(rows: &Map, account: &str) -> BTreeSet<String> {
    rows.iter()
        .filter(|(_, row)| row.get("owned_by").unwrap_or(row).as_str() == Some(account))
        .map(|(name, _)| name.clone())
        .collect()
}

fn roles(rows: &Map, account: &str) -> BTreeSet<String> {
    rows.keys()
        .filter_map(|link| {
            let (holder, role) = link.split_once('|').unwrap();
            (holder == account).then(|| role.to_owned())
        })
        .collect()
}

/// The names of the permissions in a row, in order.
fn permissions(row: &Value) -> Vec<String> {
    let permissions = row.as_array().unwrap().iter();
    let mut names: Vec<_> = permissions
        .map(|permission| permission["name"].as_str().unwrap().to_owned())
        .collect();
    names.sort_unstable();
    names
}

// ---- the small State ----

const EMPTY: &str = r#"{"revert":{},"blocks":{}}"#;
const HEIGHT: u64 = 22_508;
/// Time of block A. Every deadline of the small State is long over.
const TIME: u64 = 1_797_979_802_571;
/// Deadline of the open proposal.
const DEADLINE: u64 = 1_000;
/// Rows that the conversion of the accounts writes. The other converters write [`owners::FIELDS`]
/// and the storage.
const ACCOUNTS: [&str; 10] = [
    "accounts",
    "account_controllers",
    "account_aliases",
    "account_rekey_records",
    "account_recovery_policies",
    "account_recovery_requests",
    "contract_subject_bindings",
    "asset_definitions",
    "assets",
    "asset_metadata",
];
const COUNTERS: &str = "fee_sponsor_budget_counters";
const PROGRAMS: &str = "fee_sponsor_programs";
const PERMISSIONS: &str = "account_permissions";

/// The converter that refused, and its code.
#[derive(Debug, PartialEq, Eq)]
struct Refused {
    table: &'static str,
    code: u32,
}

/// Four guardians with their stakes, an account of two signers with two aliases, and one of two
/// signers without an alias. Both share a signer. The account with the aliases has a finished,
/// a cancelled and an open proposal, the other one a finished proposal.
struct Small {
    pair: Pair,
    /// The tables that no act changes.
    rest: BTreeMap<String, String>,
    world: World,
}

/// The converted small State.
struct Carried {
    world: BTreeMap<String, String>,
    measured: Measured,
}

/// The account with two aliases.
fn aliased() -> AccountController {
    shared(2, &[31, 32])
}

/// The account without an alias.
fn plain() -> AccountController {
    shared(1, &[32, 33])
}

fn act(number: u8, time: u64) -> Act {
    Act {
        time,
        height: 100 + u64::from(number),
        entry: Hash::new([7, number]),
    }
}

fn alias(name: &str) -> AccountAlias {
    let text = format!(r#"{{"label":"{name}","domain":null,"dataspace":1}}"#);
    json::from_str(&text).unwrap()
}

/// The alias as the key of a table.
fn alias_key(name: &str) -> String {
    json::to_json(&alias(name)).unwrap()
}

/// The key of a row as the State writes it.
fn written(key: &impl JsonKeyCodec) -> String {
    let mut quoted = String::new();
    key.encode_json_key(&mut quoted);
    json::from_str(&quoted).unwrap()
}

fn permission(name: &str, payload: &str) -> Value {
    json::from_str(&format!(r#"{{"name":"{name}","payload":{payload}}}"#)).unwrap()
}

fn object<'a>(members: impl Iterator<Item = (&'a str, &'a str)>) -> String {
    let members: Vec<_> = members
        .map(|(name, text)| format!(r#""{name}":{text}"#))
        .collect();
    format!("{{{}}}", members.join(","))
}

/// A row of this release as the old one writes it: with the old literal of each account.
fn rewritten(row: &impl json::JsonSerialize, accounts: &[&AccountController]) -> String {
    let mut text = json::to_json(row).unwrap();
    for who in accounts {
        text = text.replace(&new_literal(who), &literal(who));
    }
    text
}

impl Small {
    fn new() -> Self {
        let pair = inventory::fixture::pair();
        let (world, rest) = {
            let state = reconstruct::parts(&pair.source).unwrap();
            let mut tables = reconstruct::parts(&state["world"]).unwrap();
            let more = owners::FIELDS.iter().copied();
            for name in more.chain(["tx_sequences", STORAGE]) {
                tables.entry(name).or_insert(Cow::Borrowed(EMPTY));
            }
            let texts = tables.iter();
            let rest = texts.map(|(name, text)| ((*name).to_owned(), text.to_string()));
            (World::read(&tables), rest.collect())
        };
        let mut small = Self { pair, rest, world };
        small.fill();
        small
    }

    /// The same State once more.
    fn again(&self) -> Self {
        Self {
            pair: inventory::fixture::pair(),
            rest: self.rest.clone(),
            world: self.world.clone(),
        }
    }

    fn fill(&mut self) {
        let (aliased, plain) = (aliased(), plain());
        let details = |label| {
            typed(&AccountDetails::new(
                Metadata::default(),
                label,
                None,
                vec![],
            ))
        };
        let world = &mut self.world;
        for (who, label) in [
            (&aliased, Some(alias("primary"))),
            (&plain, None),
            // The signer 31 has an alias, 32 and 33 have none.
            (&single(31), Some(alias("first"))),
        ] {
            world.put("accounts", literal(who), details(label));
        }
        for who in [&aliased, &plain] {
            world.install_policy(who, STANDARD_LIMIT);
        }
        world.index();
        for (name, who) in [
            ("primary", &aliased),
            ("secondary", &aliased),
            ("first", &single(31)),
        ] {
            world.lease(name, who);
            world.put(
                "account_aliases",
                alias_key(name),
                Value::from(literal(who)),
            );
            let record = [
                ("label", typed(&alias(name))),
                ("active_account_id", Value::from(literal(who))),
                ("active_signatory", typed(&who.single_signatory().cloned())),
                ("previous_account_ids", Value::Array(vec![])),
                ("previous_signatories", Value::Array(vec![])),
                ("transition_provenance", Value::Array(vec![])),
            ];
            let record: Map = record
                .into_iter()
                .map(|(name, value)| (name.to_owned(), value))
                .collect();
            world.put("account_rekey_records", alias_key(name), record.into());
        }
        for who in [&aliased, &plain] {
            let finished = world.propose(who, 1, DEADLINE);
            world.close(&finished, Closed::Finalized, act(1, 50));
        }
        let cancelled = world.propose(&aliased, 2, DEADLINE);
        world.close(&cancelled, Closed::Canceled, act(2, 60));
        world.propose(&aliased, 3, DEADLINE);
        self.property();
        self.recovery();
    }

    /// Money, property and rights of the account with the aliases.
    fn property(&mut self) {
        let account = aliased();
        let world = &mut self.world;
        let definition = |seed: u8| {
            let mut id = [seed; 16];
            (id[6], id[8]) = (0x47, 0x87);
            AssetDefinitionId::from_uuid_bytes(id).unwrap()
        };
        for (id, policy, owner, supply) in [
            (
                definition(1),
                AssetBalancePolicy::DataspaceRestricted,
                &account,
                "12",
            ),
            (definition(2), AssetBalancePolicy::Global, &single(2), "9"),
        ] {
            let row = AssetDefinition::numeric(id.clone(), "points", policy, None);
            let mut row = typed(&row.build(&new_id(owner)));
            for (field, value) in [
                ("owned_by", literal(owner)),
                ("total_quantity", supply.into()),
            ] {
                *row.get_mut(field).unwrap() = Value::from(value);
            }
            world.put("asset_definitions", id.to_string(), row);
        }
        for (id, holder, scope, amount) in [
            (1, &account, "#dataspace:7", "5"),
            (1, &account, "#dataspace:8", "4"),
            (1, &single(1), "#dataspace:7", "3"),
            (2, &account, "", "9"),
        ] {
            let bucket = format!("{}#{}{scope}", definition(id), literal(holder));
            world.put("assets", bucket, Value::from(amount));
        }
        let bucket = format!("{}#{}", definition(2), literal(&account));
        let note = json::from_str(r#"{"note":"mine"}"#).unwrap();
        world.put("asset_metadata", bucket, note);

        let domain = DomainId::try_new("unit", "universal").unwrap();
        let mut row = typed(&Domain::new(domain.clone()).build(&new_id(&account)));
        *row.get_mut("owned_by").unwrap() = Value::from(literal(&account));
        world.put("domains", written(&domain), row);
        world.put(
            "provider_owners",
            written(&ProviderId::new([3; 32])),
            Value::from(literal(&account)),
        );
        world.put(
            "account_roles",
            format!("{}|auditor", literal(&account)),
            Value::Null,
        );

        // The old release removes each permission that names the account when its ID changes,
        // except the one to read its proposals.
        let of = |who: &AccountController| format!(r#"{{"account":"{}"}}"#, literal(who));
        let read = format!(
            r#"{{"scope":{{"kind":"MultisigRecords","value":"{}"}}}}"#,
            literal(&account)
        );
        for (who, granted) in [
            (
                &account,
                vec![
                    permission("CanMintAssetToAccount", &of(&single(2))),
                    permission("CanModifyAccountMetadata", &of(&account)),
                ],
            ),
            (
                &single(3),
                vec![permission("CanModifyAccountMetadata", &of(&account))],
            ),
            (&single(4), vec![permission("CanReadStateScope", &read)]),
        ] {
            world.put(PERMISSIONS, literal(who), Value::Array(granted));
        }

        // The budget counter of a sponsor keeps the former ID for good.
        let counter = FeeSponsorBudgetCounter {
            key: FeeSponsorBudgetCounterKey {
                program_id: FeeSponsorProgramId::new(new_id(&single(2)), "app".parse().unwrap()),
                asset_definition_id: definition(2),
                window: FeeSponsorBudgetWindow::BeneficiaryEpoch(
                    FeeSponsorBeneficiaryEpochBudgetWindow {
                        epoch: 3,
                        beneficiary: new_id(&account),
                    },
                ),
            },
            spent: "1".parse().unwrap(),
        };
        self.sponsors(COUNTERS, &counter.key, &counter, &[&account, &single(2)]);
    }

    /// One row in a table of the sponsors, which no change of an account moves.
    fn sponsors(
        &mut self,
        table: &str,
        key: &impl JsonKeyCodec,
        row: &impl json::JsonSerialize,
        accounts: &[&AccountController],
    ) {
        let mut name = String::new();
        key.encode_json_key(&mut name);
        for who in accounts {
            name = name.replace(&new_literal(who), &literal(who));
        }
        let row = rewritten(row, accounts);
        let text = format!(r#"{{"revert":{{}},"blocks":{{{name}:{row}}}}}"#);
        self.rest.insert(table.to_owned(), text);
    }

    /// Both guardians agreed to give the account other signers. Anybody may finish it.
    fn recovery(&mut self) {
        let (account, guardians) = (aliased(), [single(1), single(2)]);
        let everybody = [&account, &guardians[0], &guardians[1]];
        let voters = guardians.each_ref().map(new_id);
        let policy = AccountRecoveryPolicy::new(
            voters
                .iter()
                .map(|guardian| RecoveryGuardian::new(guardian.clone(), 1))
                .collect(),
            2,
            NonZeroU64::MIN,
        )
        .unwrap();
        let mut request = AccountRecoveryRequest::new(
            alias("primary"),
            NonZeroU64::MIN,
            new_id(&account),
            shared(2, &[31, 41]),
            voters[0].clone(),
            1,
        );
        for guardian in &voters {
            request.approve(guardian);
        }
        for (table, row) in [
            ("account_recovery_policies", rewritten(&policy, &everybody)),
            ("account_recovery_requests", rewritten(&request, &everybody)),
        ] {
            let row = json::from_str(&row).unwrap();
            self.world.put(table, alias_key("primary"), row);
        }
    }

    /// Close every open proposal of the account and give it another controller.
    fn change(
        &mut self,
        former: AccountController,
        next: AccountController,
    ) -> [AccountController; 2] {
        self.world.invalidate(&former, act(8, 500));
        self.world.replace(&former, &next);
        [former, next]
    }

    /// The converted World, or the first refusal. The order is that of the conversion.
    fn carry(&self) -> Result<Carried, Refused> {
        let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
        let changed = self.world.write();
        let mut world: Parts<'_> = self
            .rest
            .iter()
            .map(|(name, text)| (name.as_str(), Cow::Borrowed(text.as_str())))
            .collect();
        for (name, text) in &changed {
            world.insert(*name, Cow::Borrowed(text.as_str()));
        }
        let members =
            |state: &Parts<'_>| object(state.iter().map(|(name, text)| (*name, text.as_ref())));
        let refused = |table| move |code| Refused { table, code };

        let addresses = reconstruct::source_accounts(&world)
            .map_err(refused("accounts"))?
            .addresses;
        let escrow = AccountId::protocol(LOCALNET_GAS_CUSTODY, &[&genesis_escrow_seed().unwrap()]);
        let (accounts, projected) =
            reconstruct::account_projection(&world, &escrow).map_err(refused("accounts"))?;
        assert_eq!(projected, addresses);
        let mut target = world.clone();
        let mut accept = |name: &'static str, text: &str| {
            // The node reads the table with its own types.
            let text =
                encoding::owner_table(name, text).unwrap_or_else(|error| panic!("{name}: {error}"));
            target.insert(name, Cow::Owned(text));
        };
        for name in ACCOUNTS {
            let table = &accounts[name];
            let [revert, blocks] = ["revert", "blocks"].map(|image| json::to_json(&table[image]));
            let images = [("revert", revert.unwrap()), ("blocks", blocks.unwrap())];
            let text = object(images.iter().map(|(name, text)| (*name, text.as_str())));
            accept(name, &text);
        }
        for &name in owners::FIELDS {
            let text = owners::convert(name, &world[name], &addresses).map_err(refused(name))?;
            accept(name, &text);
        }
        let sources = asset_state::Sources::read(&world).map_err(refused("sources"))?;
        let (storage, evidence, _) =
            asset_state::custody(&world[STORAGE], &addresses, &sources, HEIGHT, TIME, [7; 32])
                .map_err(refused(STORAGE))?;
        asset_state::verify_reservations(&storage).map_err(refused(STORAGE))?;
        target.insert(STORAGE, Cow::Owned(storage));

        // The comparison of accounts, balances, permissions and roles by other code. It also
        // needs the stakes of both States.
        let [source, target_state] = [(&self.pair.source, &world), (&self.pair.target, &target)]
            .map(|(state, world)| {
                let mut state = reconstruct::parts(state).unwrap();
                state.insert("world", Cow::Owned(members(world)));
                members(&state)
            });
        let Pair { required, npos, .. } = &self.pair;
        let compared = inventory::compare(&source, &target_state, required, npos);
        assert!(compared.is_ok(), "{}", compared.unwrap_err());

        let read = Target::read(target);
        let measured = read.check_multisig(&self.world);
        assert_eq!(
            (evidence.registry, evidence.commitment()),
            measured,
            "both derivations must give the same digests"
        );
        read.check_second_derivation(&world[STORAGE], &measured);
        let world = read.world.into_iter();
        Ok(Carried {
            world: world
                .map(|(name, text)| (name.to_owned(), text.into_owned()))
                .collect(),
            measured,
        })
    }
}

impl Carried {
    fn target(&self) -> Target<'_> {
        let world = self.world.iter();
        Target::read(
            world
                .map(|(name, text)| (name.as_str(), Cow::Borrowed(text.as_str())))
                .collect(),
        )
    }

    fn reserved(&self) -> TairaReservationCommitment {
        self.measured.1
    }
}

/// What the account with the aliases leaves in the rows of other accounts, and what is left of
/// its own permissions.
fn check_rows_that_name_the_account(target: &Target<'_>, [former, next]: &[AccountController; 2]) {
    let rows = target.rows(PERMISSIONS);
    let granted = |who: &AccountController| rows.get(&new_literal(who)).cloned();
    let one = |name: &str, payload: &str| Some(Value::Array(vec![permission(name, payload)]));
    let mint = format!(r#"{{"account":"{}"}}"#, new_literal(&single(2)));
    let read = format!(
        r#"{{"scope":{{"kind":"MultisigRecords","value":"{}"}}}}"#,
        new_literal(former)
    );
    assert_eq!(granted(next), one("CanMintAssetToAccount", &mint));
    assert_eq!(granted(&single(3)), None);
    assert_eq!(granted(&single(4)), one("CanReadStateScope", &read));
    let counters = json::to_json(&Value::from(target.rows(COUNTERS))).unwrap();
    assert!(counters.contains(&new_literal(former)));
    assert!(!counters.contains(&new_literal(next)));
}

#[test]
fn a_finished_recovery_keeps_the_account_its_history_and_its_closed_proposals() {
    let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    // The recovery cancels the open proposal, or closes it as expired after its deadline.
    for time in [DEADLINE / 2, DEADLINE, 2 * DEADLINE] {
        let mut small = Small::new();
        let before = small.world.clone();
        let unchanged = small.carry().unwrap();
        assert_eq!(unchanged.reserved().count, 4);
        let accounts = small.world.recover(&alias_key("primary"), act(9, time));
        assert_eq!(accounts, [aliased(), shared(2, &[31, 41])]);
        assert!(small.world.open(&accounts[0]).is_empty());

        let carried = small.carry().unwrap();
        assert_eq!(carried.reserved(), unchanged.reserved());
        let target = carried.target();
        target.check_account(&before, &small.world, &accounts);
        check_rows_that_name_the_account(&target, &accounts);
        // The request names the former account and the proposal that the recovery closed.
        let request = &target.rows("account_recovery_requests")[&alias_key("primary")];
        let former = new_literal(&accounts[0]);
        assert_eq!(
            request["active_account_id_at_proposal"].as_str(),
            Some(former.as_str())
        );
        assert_eq!(request["status"]["status"].as_str(), Some("finalized"));
        let closed = old::proposal_id(accounts[0].clone(), [3; 32]);
        let closed: [u8; 32] = *closed.as_ref();
        assert_eq!(
            request["invalidated_multisig_proposal_ids"],
            typed(&vec![closed])
        );
    }
}

#[test]
fn a_changed_signer_or_quorum_is_carried_with_and_without_an_alias() {
    let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let unchanged = Small::new().carry().unwrap().reserved();
    for account in [aliased(), plain()] {
        for next in [other_signer(&account), other_quorum(&account)] {
            let mut small = Small::new();
            let before = small.world.clone();
            let accounts = small.change(account.clone(), next);
            let carried = small.carry().unwrap();
            assert_eq!(carried.reserved(), unchanged);
            let target = carried.target();
            target.check_account(&before, &small.world, &accounts);
            if account == aliased() {
                check_rows_that_name_the_account(&target, &accounts);
            }
            // The other account of the shared signer is as before.
            let other = if account == plain() {
                aliased()
            } else {
                plain()
            };
            let registered = small.world.registered();
            assert_eq!(registered.len(), 2);
            assert!(registered.iter().any(|row| row.account == other));
        }
    }
}

/// Three changes in a row, and the last one ends at a single key. Each former account keeps its
/// reservations, and the history names all of them.
#[test]
fn several_changes_of_one_account_are_carried() {
    let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let mut small = Small::new();
    let first = small.world.recover(&alias_key("primary"), act(9, 500));
    let mut accounts = first.to_vec();
    for (nonce, next) in [
        (5, other_quorum(&first[1])),
        (6, AccountController::single(test_key(1))),
    ] {
        let current = accounts.last().unwrap().clone();
        let open = small.world.propose(&current, nonce, DEADLINE);
        small.world.close(&open, Closed::Finalized, act(nonce, 700));
        small.world.replace(&current, &next);
        accounts.push(next);
    }
    let carried = small.carry().unwrap();
    assert_eq!(carried.reserved().count, 6);
    let target = carried.target();
    let history = &target.rows("account_rekey_records")[&alias_key("secondary")];
    let expected: Vec<_> = accounts[..3]
        .iter()
        .map(|who| Value::from(new_literal(who)))
        .collect();
    assert_eq!(history["previous_account_ids"].as_array(), Some(&expected));
    assert_eq!(
        history["active_account_id"].as_str(),
        Some(new_literal(&accounts[3]).as_str())
    );
    let controllers = target.rows("account_controllers");
    for who in &accounts {
        assert_eq!(controllers[&new_literal(who)], typed(who));
    }
}

#[test]
fn a_multisig_account_replaced_by_a_single_key_is_carried() {
    let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let unchanged = Small::new().carry().unwrap();
    for account in [aliased(), plain()] {
        let mut small = Small::new();
        let before = small.world.clone();
        let accounts = small.change(account, AccountController::single(test_key(1)));
        let carried = small.carry().unwrap();
        assert_eq!(carried.reserved(), unchanged.reserved());
        carried
            .target()
            .check_account(&before, &small.world, &accounts);
        // The registration goes, and the signer that no other account has.
        let (rows, _) = carried.measured.0;
        assert_eq!((unchanged.measured.0.0, rows), (5, 3));
    }
}

/// A closed proposal is reserved like the open one was, whoever closed it, and also after the
/// account has changed. A proposal that is still alive at the cut ends with it.
#[test]
fn every_way_to_close_a_proposal_is_reserved_before_and_after_a_change() {
    let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let reserved = Small::new().carry().unwrap().reserved();
    let expired = |late_approval| Closed::Expired { late_approval };
    for (how, time) in [
        (Closed::Finalized, DEADLINE - 1),
        // The members sign the cancellation together in the name of the account.
        (Closed::Canceled, DEADLINE - 1),
        // A late approval, and an invalidation after the deadline.
        (expired(true), DEADLINE),
        (expired(false), 2 * DEADLINE),
    ] {
        let mut small = Small::new();
        let open = small.world.open(&aliased());
        assert_eq!(open.len(), 1);
        small.world.close(&open[0], how, act(3, time));
        assert_eq!(small.carry().unwrap().reserved(), reserved);
        for next in [other_signer(&aliased()), other_quorum(&aliased())] {
            let mut small = small.again();
            let before = small.world.clone();
            small.world.replace(&aliased(), &next);
            let carried = small.carry().unwrap();
            assert_eq!(carried.reserved(), reserved);
            carried
                .target()
                .check_account(&before, &small.world, &[aliased(), next]);
        }
    }

    let mut small = Small::new();
    small.world.propose(&aliased(), 4, TIME + 1);
    let alive = small.carry().unwrap().reserved();
    assert_eq!(alive.count, 5);
    small.world.invalidate(&aliased(), act(4, 500));
    assert_eq!(small.carry().unwrap().reserved(), alive);
}

const fn refusal(table: &'static str, code: u32) -> Refused {
    Refused { table, code }
}

/// A change of the signers does not move the sponsor of a fee program. The history of an alias
/// names the former ID. Without an alias nothing does, and the sponsor holds the money of the
/// program, so somebody has to decide.
#[test]
fn a_sponsor_without_an_alias_that_changed_its_signers_is_refused_by_name() {
    let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    for (account, refused) in [(aliased(), None), (plain(), Some(refusal(PROGRAMS, 505)))] {
        let mut small = Small::new();
        let id = FeeSponsorProgramId::new(new_id(&account), "fees".parse().unwrap());
        let program = FeeSponsorProgram::new(id.clone(), new_id(&single(2)));
        small.sponsors(PROGRAMS, &id, &program, &[&account, &single(2)]);
        assert!(small.carry().is_ok());
        let accounts = small.change(account.clone(), other_signer(&account));
        let carried = small.carry();
        if let Ok(carried) = &carried {
            let programs = &carried.world[PROGRAMS];
            assert!(programs.contains(&new_literal(&accounts[0])));
            assert!(!programs.contains(&new_literal(&accounts[1])));
        }
        assert_eq!(carried.err(), refused);
    }
}

/// The registration of a multisig account names the keys of its signers. The old release leaves
/// it as it is when the account of a signer gets another key, or becomes a multisig account
/// itself. The history of an alias names the former ID of the signer. Without an alias nothing
/// does.
#[test]
fn a_signer_without_an_alias_that_takes_another_key_is_refused_by_name() {
    let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    for (signer, refused) in [(31, None), (33, Some(refusal(STORAGE, 1133)))] {
        for next in [AccountController::single(test_key(1)), shared(2, &[51, 52])] {
            let mut small = Small::new();
            let before = small.world.clone();
            let accounts = [single(signer), next];
            small.world.replace(&accounts[0], &accounts[1]);
            let carried = small.carry();
            if let Ok(carried) = &carried {
                carried
                    .target()
                    .check_account(&before, &small.world, &accounts);
            }
            assert_eq!(carried.err(), refused);
        }
    }
}

/// An account with one key becomes a multisig account, and later it has one key again. The old
/// release takes no former key back, so the last key is a new one. One of the two accounts has
/// an alias and also signs for another account, and the other one has neither.
#[test]
fn a_single_key_that_becomes_a_multisig_account_and_goes_back_is_carried() {
    let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let unchanged = Small::new().carry().unwrap();
    for seed in [31, 50] {
        let mut small = Small::new();
        let first = single(seed);
        if seed == 50 {
            small.world.open_account(&first);
            let link = format!("{}|auditor", literal(&first));
            small.world.put("account_roles", link, Value::Null);
        }
        let several = shared(2, &[32, 51, 52]);
        let last = AccountController::single(test_key(1));
        let before = small.world.clone();
        small.world.replace(&first, &several);
        let carried = small.carry().unwrap();
        // One more registration, and the two signers that had no account before.
        let rows = |carried: &Carried| carried.measured.0.0;
        assert_eq!((rows(&unchanged), rows(&carried)), (5, 8));
        assert_eq!(carried.reserved(), unchanged.reserved());
        let accounts = [first, several];
        carried
            .target()
            .check_account(&before, &small.world, &accounts);

        // A proposal of the time between the two changes stays reserved.
        let [_, several] = accounts;
        let open = small.world.propose(&several, 7, DEADLINE);
        small.world.close(&open, Closed::Finalized, act(7, 700));
        let before = small.world.clone();
        small.world.replace(&several, &last);
        let carried = small.carry().unwrap();
        assert_eq!(rows(&carried), 5);
        assert_eq!(carried.reserved().count, unchanged.reserved().count + 1);
        carried
            .target()
            .check_account(&before, &small.world, &[several, last]);
    }
}

/// Anybody can register a multisig account until the last block, with a home domain or without
/// one and with any time limit. The names of its roles hold the domain, and the owner of the
/// domain gets the roles too.
#[test]
fn a_new_multisig_account_with_or_without_a_home_domain_is_carried() {
    let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let unchanged = Small::new().carry().unwrap();
    let limit = NonZeroU64::new(77).unwrap();
    for home in [None, Some(DomainId::try_new("unit", "universal").unwrap())] {
        let mut small = Small::new();
        let who = shared(2, &[33, 51]);
        small.world.open_multisig(&who, home.as_ref(), limit);
        let registered = small.world.registered();
        let row = registered.iter().find(|row| row.account == who).unwrap();
        assert_eq!((&row.home, row.limit), (&home, limit));

        // `carry` compares the registration with its domain and its time limit.
        let carried = small.carry().unwrap();
        assert_eq!(carried.measured.0.0, unchanged.measured.0.0 + 2);
        assert_eq!(carried.reserved(), unchanged.reserved());
        let target = carried.target();
        let controllers = target.rows("account_controllers");
        assert_eq!(controllers[&new_literal(&who)], typed(&who));
        let account = &target.rows("accounts")[&new_literal(&who)];
        let note = &account["metadata"]["iroha:multisig_home_domain"];
        assert_eq!(*note, home.as_ref().map_or(Value::Null, typed));
        let members = target.rows("account_roles");
        let mut own = BTreeSet::from(
            [&who, &single(33), &single(51)].map(|account| old::role_in(home.as_ref(), account)),
        );
        assert_eq!(roles(&members, &new_literal(&who)), own);
        // The owner of the domain.
        let held = roles(&members, &new_literal(&aliased()));
        assert_eq!(own.is_subset(&held), home.is_some());
        // Each signer has its own role and the one of the account.
        own.remove(&old::role_in(home.as_ref(), &single(33)));
        assert!(own.is_subset(&roles(&members, &new_literal(&single(51)))));
    }
}

/// The old release removes an account and leaves its registration, and it leaves the
/// registrations that name a removed signer. An alias does not help here, because its history
/// goes with the account. The conversion refuses until somebody registers the account again.
#[test]
fn a_removed_multisig_account_or_signer_is_refused_until_it_is_registered_again() {
    let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let reserved = Small::new().carry().unwrap().reserved();
    for who in [plain(), single(33), single(31)] {
        let mut small = Small::new();
        small.world.remove(&who);
        assert_eq!(small.carry().err(), Some(refusal(STORAGE, 1133)));
        if who.multisig_policy().is_some() {
            small.world.open_multisig(&who, None, STANDARD_LIMIT);
        } else {
            small.world.open_account(&who);
        }
        let carried = small.carry().unwrap();
        assert_eq!(carried.reserved(), reserved);
        assert!(
            carried
                .target()
                .rows("accounts")
                .contains_key(&new_literal(&who))
        );
    }
}

/// The last block may not have changed a row of the multisig store. One more block repairs that.
/// The undo rows in all other tables do not refuse: the refusal is still the one of the store.
#[test]
fn an_act_in_block_a_itself_is_refused_by_name() {
    let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let acts: [fn(&mut Small); 5] = [
        |small| {
            small.world.recover(&alias_key("primary"), act(9, 500));
        },
        |small| {
            small.change(aliased(), other_quorum(&aliased()));
        },
        |small| {
            small.world.invalidate(&aliased(), act(9, 500));
        },
        |small| {
            small.world.replace(&single(31), &shared(2, &[51, 52]));
        },
        |small| {
            let who = shared(2, &[33, 51]);
            small.world.open_multisig(&who, None, STANDARD_LIMIT);
        },
    ];
    for act in acts {
        let mut small = Small::new();
        let before = small.world.clone();
        act(&mut small);
        assert!(small.carry().is_ok());
        small.world.written_by_the_last_block(&before);
        assert_eq!(small.carry().err(), Some(refusal(STORAGE, 1296)));
    }
}

/// A new key for an account with one key writes nothing in the multisig store. Such an act may
/// stand in the last block: every converter here reads its undo rows. They restore exactly the
/// converted State without the act.
///
/// This small State has no proposal of the Parliament and does not touch the validators. The
/// undo rows there have their own tests, in `parliament` and in `stakes`.
#[test]
fn a_new_key_in_block_a_itself_is_carried_with_its_undo_rows() {
    let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let mut small = Small::new();
    let before = small.world.clone();
    let accounts = [single(31), AccountController::single(test_key(1))];
    small.world.replace(&accounts[0], &accounts[1]);
    small.world.written_by_the_last_block(&before);
    let (carried, without) = (small.carry().unwrap(), Small::new().carry().unwrap());
    let (target, without) = (carried.target(), without.target());
    target.check_account(&before, &small.world, &accounts);
    // The act touched every citizen, and changed none.
    let citizens: Value = json::from_str(&target.world["citizens"]).unwrap();
    let touched = citizens["revert"].as_object().unwrap().len();
    assert_eq!(touched, target.rows("citizens").len());
    assert!(touched > 0);
    for table in ACCOUNTS.iter().chain(owners::FIELDS).chain([&STORAGE]) {
        assert_eq!(
            target.rows_before(table),
            without.rows_before(table),
            "{table}"
        );
    }
}

// ---- the captured State ----

/// The seat of a rehearsal, from the same environment as the tests in `tests.rs`.
struct Rehearsal {
    archive: PathBuf,
    height: u64,
    block: [u8; 32],
    result: [u8; 32],
    snapshot: PathBuf,
    local: PathBuf,
}

impl Rehearsal {
    fn from_env() -> Self {
        let get = |name: &str| env::var(name).unwrap_or_else(|_| panic!("set {name}"));
        Self {
            // One folder for each seat, separated by a colon. The first one is enough.
            archive: env::split_paths(&get("TAIRA_CUT_ARCHIVES")).next().unwrap(),
            height: get("TAIRA_CUT_HEIGHT").parse().unwrap(),
            block: digest(&get("TAIRA_CUT_BLOCK")).unwrap(),
            result: digest(&get("TAIRA_CUT_RESULT")).unwrap(),
            snapshot: get("TAIRA_CUT_SNAPSHOT").into(),
            local: get("TAIRA_CUT_LOCAL").into(),
        }
    }

    fn text(&self) -> String {
        fs::read_to_string(self.snapshot.join(SNAPSHOT)).unwrap()
    }

    /// Run the whole conversion on this text, with a receipt that nobody signed.
    fn convert(&self, text: &str) -> (Converted, Source) {
        let folder = tempfile::tempdir().unwrap();
        let snapshot = folder.path().canonicalize().unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            fs::set_permissions(&snapshot, fs::Permissions::from_mode(0o700)).unwrap();
        }
        publish(&snapshot.join(SNAPSHOT), text.as_bytes()).unwrap();
        let seat = Seat {
            archive: &self.archive,
            height: self.height,
            block: self.block,
            result: self.result,
            snapshot: &snapshot,
            local: &self.local,
            release: Path::new("unused"),
        };
        let list = accepted_on_file(&self.local).unwrap();
        assemble(&seat, Accepted::Unsigned(&list), |cut, input, committee| {
            let (draft, _, _) = reconstruct::runtime_draft(input, cut.height, committee)
                .map_err(|code| format!("runtime draft refused ({code})"))?;
            let state = reconstruct::parts(input).unwrap();
            let world = reconstruct::parts(&state["world"]).unwrap();
            let source = SourceCut {
                height: cut.height,
                block: cut.block,
                snapshot_sha256: cut.snapshot_sha256,
            };
            Ok(commission::Approved {
                request: Request::for_cut(&draft, committee, source, [3; 32], [4; 32], [5; 32])?,
                receipt: b"synthetic receipt of a rehearsal".to_vec(),
                outcomes: carry::retain_all(
                    &world["contract_code"],
                    &world["contract_manifests"],
                    &world["contract_instances"],
                    &world["contract_subject_bindings"],
                )
                .map_err(|refusal| refusal.to_string())?,
            })
        })
        .unwrap_or_else(|error| panic!("{error}"))
    }
}

/// A member of a JSON object as a part of its text.
fn borrowed<'a>(parts: &Parts<'a>, name: &str) -> &'a str {
    match parts[name] {
        Cow::Borrowed(text) => text,
        Cow::Owned(_) => panic!("{name} is a copy"),
    }
}

/// Where `part` stands in `text`.
fn place(text: &str, part: &str) -> Range<usize> {
    let start = part.as_ptr().addr() - text.as_ptr().addr();
    let range = start..start + part.len();
    assert_eq!(text[range.clone()].as_ptr(), part.as_ptr());
    range
}

/// The captured text with the tables that the acts changed. Every other byte stays.
fn spliced(text: &str, before: &World, after: &World) -> String {
    let state = reconstruct::parts(text).unwrap();
    let world = reconstruct::parts(borrowed(&state, "world")).unwrap();
    let [was, is] = [before, after].map(World::write);
    let mut changes: Vec<_> = is
        .iter()
        .filter(|(name, table)| was[*name] != **table)
        .map(|(name, table)| (place(text, borrowed(&world, name)), table))
        .collect();
    changes.sort_by_key(|(range, _)| range.start);
    let mut edited = String::with_capacity(text.len());
    let mut from = 0;
    for (range, table) in changes {
        edited.push_str(&text[from..range.start]);
        edited.push_str(table);
        from = range.end;
    }
    edited.push_str(&text[from..]);
    edited
}

/// The accounts that the tests change. A rule chooses them, so no name is in the code.
struct Chosen {
    /// The account of the only open proposal. It has an alias and finished proposals.
    owner: AccountController,
    open: StatePath,
    /// The alias of the only recovery that is waiting.
    alias: String,
    pending: AccountController,
    /// The next account with an alias and a finished proposal.
    other: AccountController,
    /// The accounts without an alias.
    plain: Vec<AccountController>,
}

impl Chosen {
    fn of(world: &World) -> Self {
        let mut waiting = world.waiting().into_iter();
        let (Some((open, owner)), None) = (waiting.next(), waiting.next()) else {
            panic!("the captured State has one open proposal")
        };
        let mut requests = world.rows("account_recovery_requests").iter();
        let (Some((alias, request)), None) = (requests.next(), requests.next()) else {
            panic!("the captured State has one recovery")
        };
        let account = request["active_account_id_at_proposal"].as_str().unwrap();
        let pending = old::controller(account);
        let registered = world.registered().into_iter().map(|row| row.account);
        let (named, plain): (Vec<_>, Vec<_>) =
            registered.partition(|who| !world.aliases(who).is_empty());
        let other = named
            .into_iter()
            .find(|who| *who != owner && *who != pending && world.closed(who) > 0)
            .unwrap();
        assert!(world.closed(&owner) > 0);
        assert_eq!(plain.len(), 2);
        Self {
            owner,
            open,
            alias: alias.clone(),
            pending,
            other,
            plain,
        }
    }
}

/// The State whose digests are below.
const PINNED: u64 = 22_508;
/// The reservations of every one of these States: 86 closed proposals and the open one.
const RESERVED: (u32, &str) = (
    87,
    "1c902f6479790bdfaf556de7013676f82d94aa1b2dd78ba1d92a89315ba74bde",
);

/// Put acts into the captured State, convert it and check the result. `expected` is the number
/// of accounts, the number of multisig accounts, and rows and digest of the registry.
fn converts(
    acts: impl FnOnce(&mut World, &Chosen, u64) -> Vec<[AccountController; 2]>,
    expected: (usize, usize, u32, &str),
) {
    let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let rehearsal = Rehearsal::from_env();
    assert_eq!(rehearsal.height, PINNED, "the digests are for this State");
    let text = rehearsal.text();
    let state = reconstruct::parts(&text).unwrap();
    let tip: Value = json::from_str(&state["native_execution_tip"]).unwrap();
    let time = tip["blocks"]["creation_time_ms"].as_u64().unwrap();
    let before = World::read(&reconstruct::parts(&state["world"]).unwrap());
    let chosen = Chosen::of(&before);
    let mut after = before.clone();
    let moved = acts(&mut after, &chosen, time);
    let edited = spliced(&text, &before, &after);
    assert_ne!(edited, text);

    let (made, source) = rehearsal.convert(&edited);
    let converted = reconstruct::parts(&made.text).unwrap();
    let world = reconstruct::parts(&converted["world"]).unwrap();
    let compared = reconstruct::verify_unsigned(
        str::from_utf8(&source.snapshot).unwrap(),
        &converted["sccp"],
        &world,
        made.cut.height,
        &source.approved.request,
        &source.approved.outcomes,
        &source.committee,
        &source.inputs,
    );
    assert_eq!(compared.map_err(|refusal| refusal.to_string()), Ok(()));

    let target = Target::read(world);
    let measured = target.check_multisig(&after);
    let registry = (made.registry.rows, made.registry.sha256);
    assert_eq!((registry, made.reservations()), measured);
    let source_state = reconstruct::parts(&edited).unwrap();
    let source_world = reconstruct::parts(borrowed(&source_state, "world")).unwrap();
    target.check_second_derivation(&source_world[STORAGE], &measured);
    for accounts in &moved {
        target.check_account(&before, &after, accounts);
    }
    let (count, sha256) = RESERVED;
    let reserved = made.reservations();
    assert_eq!(
        (reserved.count, hex::encode(reserved.sha256).as_str()),
        (count, sha256)
    );
    let found = (
        made.compared.accounts,
        made.compared.multisig_accounts,
        registry.0,
        hex::encode(registry.1),
    );
    let (accounts, multisig, rows, sha256) = expected;
    assert_eq!(found, (accounts, multisig, rows, sha256.to_owned()));
}

/// Without this the other ignored tests would show nothing about the old release: the model
/// must give the rows that it wrote.
#[test]
#[ignore = "needs the archives and the snapshot of the original network"]
fn the_model_of_the_old_release_writes_the_captured_rows() {
    let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let text = Rehearsal::from_env().text();
    let state = reconstruct::parts(&text).unwrap();
    let world = reconstruct::parts(&state["world"]).unwrap();
    let captured = World::read(&world);
    let rows = captured.write();
    assert!(rows[STORAGE] == world[STORAGE], "the storage text changed");
    assert_eq!(spliced(&text, &captured, &captured), text);

    // Notes, roles, registrations and the index of the signers, once more for every account.
    // Not one byte may change.
    let registered = captured.registered();
    assert!(registered.len() > 2);
    let mut again = captured.clone();
    for row in &registered {
        again.install_policy(&row.account, row.limit);
    }
    again.index();
    for (name, table) in again.write() {
        assert!(rows[name] == table, "{name}");
    }
    for row in registered {
        let (aliases, leases) = (
            captured.aliases(&row.account),
            captured.leases(&row.account),
        );
        assert!(leases.len() >= aliases.len());
    }
}

/// The recovery that is waiting in the captured State is finished, and somebody approves the
/// expired proposal of another account.
#[test]
#[ignore = "needs the archives and the snapshot of the original network"]
fn a_finished_recovery_and_a_late_approval_pass_the_whole_conversion() {
    converts(
        |world, chosen, time| {
            let act = Act {
                time: time - 1,
                height: PINNED - 1,
                entry: Hash::new([7]),
            };
            let late = Closed::Expired {
                late_approval: true,
            };
            world.close(&chosen.open, late, act);
            let accounts = world.recover(&chosen.alias, act);
            assert_eq!(accounts[0], chosen.pending);
            vec![accounts]
        },
        (
            4_528,
            41,
            109,
            "dce62cfa9c6abf6d1c132cfc597ffe15ea69d61043ed0a1e621ffe47bb2885e1",
        ),
    );
}

/// The quorum of the account with the open proposal changes after the deadline, a signer of an
/// account without an alias changes, and another account gets a single key.
#[test]
#[ignore = "needs the archives and the snapshot of the original network"]
fn an_expired_proposal_and_three_changed_accounts_pass_the_whole_conversion() {
    converts(
        |world, chosen, time| {
            let act = Act {
                time: time - 1,
                height: PINNED - 1,
                entry: Hash::new([7]),
            };
            assert_eq!(world.invalidate(&chosen.owner, act).len(), 1);
            let moved = vec![
                [chosen.owner.clone(), other_quorum(&chosen.owner)],
                [chosen.plain[0].clone(), other_signer(&chosen.plain[0])],
                [chosen.other.clone(), AccountController::single(test_key(1))],
            ];
            for [former, next] in &moved {
                world.replace(former, next);
            }
            moved
        },
        (
            4_529,
            40,
            105,
            "0ef5fcf814119d0589949023945f8f3fdd409235cb63b7adfd728b437587dc4a",
        ),
    );
}

/// A signer of the account with the open proposal changes before the deadline, which cancels
/// it. The quorum of another account changes, and one without an alias gets a single key.
#[test]
#[ignore = "needs the archives and the snapshot of the original network"]
fn a_cancelled_proposal_and_three_changed_accounts_pass_the_whole_conversion() {
    converts(
        |world, chosen, _| {
            let act = Act {
                time: world.deadline(&chosen.open) - 1,
                height: 20_000,
                entry: Hash::new([7]),
            };
            assert_eq!(world.invalidate(&chosen.owner, act).len(), 1);
            let moved = vec![
                [chosen.owner.clone(), other_signer(&chosen.owner)],
                [
                    chosen.plain[1].clone(),
                    AccountController::single(test_key(1)),
                ],
                [chosen.other.clone(), other_quorum(&chosen.other)],
            ];
            for [former, next] in &moved {
                world.replace(former, next);
            }
            moved
        },
        (
            4_529,
            40,
            106,
            "2e0c7bc7690f83880c9e4ad2649d845a3987adf8e683f332501cd7534e87486d",
        ),
    );
}
