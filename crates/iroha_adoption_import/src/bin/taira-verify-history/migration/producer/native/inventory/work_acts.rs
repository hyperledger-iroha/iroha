//! Work that ordinary accounts leave behind, for tests: triggers, an attempt in Parliament with a
//! ballot and a credential, and programs without a manifest.
//!
//! [`worked`] adds the rows to the World of any old State, or to the one of its converted State.
//! One trigger goes on. It names three accounts in its selector and three in its instruction, and
//! one of them is not registered. Nothing else goes on. No rule of the old release is checked,
//! and nothing is signed.

use super::{
    fixture::old,
    office_acts::{Form, OTHER, OWNER, some},
    open_acts::extended,
    stake_acts::{joined, object},
    wire::{join, reframed, split},
    *,
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use iroha_crypto::Hash;
use iroha_data_model::{
    asset::AssetBalanceScope,
    events::data::{DataEventFilter, prelude::AssetEventFilter},
    isi::prelude::{InstructionBox, Transfer, TransferBox},
    sccp::escrow::sccp_taira_xor_asset_definition_id,
};
use norito::codec::Encode as _;

const TRIGGERS: &str = "triggers";
const CODES: &str = "contract_code";
/// The stores of the triggers in the order of both releases, then the index and the programs.
const STORES: [&str; 6] = [
    "data_triggers",
    "pipeline_triggers",
    "time_triggers",
    "by_call_triggers",
    "ids",
    "contracts",
];
/// The trigger that goes on, the one that brought a program, and one that the last block
/// removed. The rows are in the order of their IDs, also behind the captured ones.
const GOES: &str = "zz_goes";
const HEAVY: &str = "zz_heavy";
const REMOVED: &str = "zz_removed";

/// The archived rows of these acts, and how many of them are undo rows: one trigger, the attempt
/// with its two rows, one program, and what the last block removed.
pub(in crate::migration) const fn ended(last_block: bool) -> [usize; 2] {
    if last_block { [7, 2] } else { [5, 0] }
}

/// The text of a table without a row.
pub(super) const EMPTY: &str = r#"{"revert":{},"blocks":{}}"#;

/// The table without a trigger, as both releases write it.
pub(super) fn no_trigger() -> String {
    object(STORES.map(|store| (store, EMPTY)))
}

/// The three accounts. Nobody registered the last one.
struct Named {
    form: Form,
    stranger: Form,
}

impl Named {
    fn new(accounts: [&str; 2], converted: bool) -> Self {
        let stranger = old(8);
        Self {
            form: Form::new(accounts, converted),
            stranger: Form::new([stranger.as_str(); 2], converted),
        }
    }

    /// The name of a balance of the first account.
    fn balance(&self) -> Vec<u8> {
        join(&[
            self.form.account(OWNER),
            sccp_taira_xor_asset_definition_id().encode(),
            AssetBalanceScope::Global.encode(),
        ])
    }
}

/// The frame of a choice with other members in its one value. The rest stays.
fn changed<const N: usize>(frame: &[u8], members: [(usize, Vec<u8>); N]) -> Vec<u8> {
    let change = |choice: &[u8]| {
        let (number, value) = choice.split_at_checked(4)?;
        let [value] = split(value)?[..] else {
            return None;
        };
        let mut own: Vec<_> = split(value)?.iter().map(|own| own.to_vec()).collect();
        for (at, member) in members {
            *own.get_mut(at)? = member;
        }
        Some([number.to_vec(), join(&[join(&own)])].concat())
    };
    reframed(frame, change).unwrap()
}

/// The selector and the instruction of the trigger that goes on, as JSON strings. This release
/// writes them with its own types, and the old form differs only in the accounts.
fn texts(accounts: [&str; 2], converted: bool) -> [String; 2] {
    let ids = Named::new(accounts, true);
    let id = |form: &Form, who| AccountId::parse_encoded(&form.text(who)).unwrap();
    let [owner, other] = [OWNER, OTHER].map(|who| id(&ids.form, who));
    let stranger = id(&ids.stranger, OWNER);
    let balance = AssetId::new(sccp_taira_xor_asset_definition_id(), owner);
    let selector = DataEventFilter::Asset(
        AssetEventFilter::new()
            .for_asset(balance.clone())
            .for_transfer_source_account(other)
            .for_transfer_destination_account(stranger.clone()),
    );
    let selector = norito::encode_canonical(&selector).unwrap();
    let transfer = TransferBox::Asset(Transfer::asset_quantity(balance, 3u32, stranger));
    let transfer = json::to_value(&InstructionBox::from(transfer)).unwrap();
    let transfer = STANDARD.decode(transfer.as_str().unwrap()).unwrap();

    let own = Named::new(accounts, converted);
    let far = own.stranger.account(OWNER);
    let selector = changed(
        &selector,
        [
            (0, some(own.balance())),
            (2, some(own.form.account(OTHER))),
            (3, some(far.clone())),
        ],
    );
    let outer = |outer: &[u8]| {
        let (name, frame): (String, Vec<u8>) = old_stakes::decoded(outer)?;
        let frame = changed(&frame, [(0, own.balance()), (2, far.clone())]);
        Some((name, frame).encode())
    };
    let transfer = reframed(&transfer, outer).unwrap();
    [selector, transfer].map(|frame| json::to_json(&STANDARD.encode(frame)).unwrap())
}

/// A trigger of the first account.
fn action(owner: &str, work: &str, selector: &str, metadata: &str) -> String {
    format!(
        r#"{{"executable":{work},"repeats":{{"Indefinitely":null}},"authority":"{owner}","filter":{selector},"retry_policy":null,"retry_state":null,"metadata":{metadata}}}"#
    )
}

/// A row in one of the stores: store, ID, the row and the row before A.
pub(super) type Row<'a> = (&'a str, &'a str, Option<String>, Option<String>);

/// The table of the triggers with these rows.
pub(super) fn with_triggers(table: &str, rows: &[Row<'_>], last_block: bool) -> String {
    let mut stores: BTreeMap<_, _> = parts(table)
        .unwrap()
        .into_iter()
        .map(|(store, text)| (store, text.into_owned()))
        .collect();
    for (store, id, now, before) in rows {
        let before = before.as_deref().filter(|_| last_block);
        let table = extended(&stores[store], id, now.as_deref(), before);
        *stores.get_mut(store).unwrap() = table;
    }
    object(STORES.map(|store| (store, stores[store].as_str())))
}

fn wrapped(row: &str) -> Option<String> {
    Some(format!(r#"{{"value":{row}}}"#))
}

/// The table of the triggers after these acts. In the last block the first trigger changed, the
/// second one began, and somebody removed the third one.
fn triggers(table: &str, accounts: [&str; 2], last_block: bool, converted: bool) -> String {
    let own = Form::new(accounts, converted);
    let [selector, transfer] = texts(accounts, converted);
    // A note keeps the old address.
    let metadata = format!(
        r#"{{"__data_scope_authorization_grantee_v1":"{}","__data_scope_authorization_v1":1,"note":"{}"}}"#,
        own.text(OTHER),
        accounts[0]
    );
    let goes = action(
        &own.text(OWNER),
        &format!(r#"{{"Instructions":[{transfer}]}}"#),
        &selector,
        &metadata,
    );
    let data = r#""Data""#;
    let table = with_triggers(
        table,
        &[
            (STORES[0], GOES, Some(goes.clone()), wrapped(&goes)),
            (STORES[4], GOES, Some(data.to_owned()), wrapped(data)),
        ],
        last_block,
    );
    if converted {
        return table;
    }
    let program = json::to_json(&Hash::new("a program")).unwrap();
    let time = r#""Time""#;
    let work = format!(r#"{{"Ivm":{program}}}"#);
    let [heavy, removed] = [work.as_str(), r#"{"Unknown":0}"#]
        .map(|work| action(accounts[0], work, r#""PreCommit""#, "{}"));
    let brought = format!(r#"{{"original_contract":"AA==","code_hash":{program},"count":1}}"#);
    let new = || Some("null".to_owned());
    with_triggers(
        &table,
        &[
            (STORES[2], HEAVY, Some(heavy), new()),
            (STORES[2], REMOVED, None, wrapped(&removed)),
            (STORES[4], HEAVY, Some(time.to_owned()), new()),
            (STORES[4], REMOVED, None, wrapped(time)),
            (STORES[5], program.trim_matches('"'), Some(brought), new()),
        ],
        last_block,
    )
}

/// [`extended`] for the programs. Their table is in the order of its keys.
fn placed(table: &str, key: &str, now: Option<&str>, before: Option<&str>) -> String {
    let table = extended(table, key, now, before);
    let images = parts(&table).unwrap();
    let [undo, now] = ["revert", "blocks"].map(|image| joined(&parts(&images[image]).unwrap()));
    object([("revert", undo.as_str()), ("blocks", now.as_str())])
}

/// Add these rows to a World. In the last block the attempt, its rows and one program began, and
/// somebody removed another program.
pub(super) fn worked(
    world: &mut Parts<'_>,
    accounts: [&str; 2],
    last_block: bool,
    converted: bool,
) {
    let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let table = triggers(&world[TRIGGERS], accounts, last_block, converted);
    world.insert(TRIGGERS, Cow::Owned(table));
    if converted {
        return;
    }
    let [attempt, proposal, seat] = ["ff", "fe", "fd"].map(|byte| byte.repeat(32));
    let mut put = |table: &'static str, key: &str, now: Option<&str>, before: Option<&str>| {
        let before = before.filter(|_| last_block);
        let text = extended(&world[table], key, now, before);
        world.insert(table, Cow::Owned(text));
    };
    let new = Some("null");
    let row = format!(
        r#"{{"attempt":{{"id":"{attempt}","proposal_content_id":"{proposal}","status":{{"status":"Active"}}}},"generations":[{{"elections":[{{"accepted":["{seat}"]}}]}}],"execution":null}}"#
    );
    put("parliament_anonymous_attempts", &attempt, Some(&row), new);
    let row =
        format!(r#"{{"context":{{"body_context":{{"governance_attempt_id":"{attempt}"}}}}}}"#);
    let ballot = "fc".repeat(64);
    put("parliament_anonymous_boards", &ballot, Some(&row), new);
    let row = r#"{"commitment":"any"}"#;
    put("parliament_anonymous_registrations", &seat, Some(row), new);
    put("parliament_anonymous_due", &attempt, Some("[]"), new);

    // Two programs without a manifest.
    let program = |name: &str| format!("0|{}", hex::encode(Hash::new(name).as_ref()));
    let before = new.filter(|_| last_block);
    let mut table = placed(&world[CODES], &program("one"), Some("[1,2]"), before);
    if last_block {
        table = placed(&table, &program("two"), None, Some(r#"{"value":[3]}"#));
    }
    world.insert(CODES, Cow::Owned(table));
}
