//! Synthetic triggers around the time of the newest captured block.
use super::super::super::reconstruct;
use super::super::{
    filters::{RetiredAccountFilter, RetiredAsset, RetiredAssetFilter},
    tests::{framed, known},
};
use super::*;
use iroha_core::smartcontracts::isi::triggers::specialized::TimeTriggerRetryState;
use iroha_data_model::{
    account::AccountController,
    asset::AssetBalanceScope,
    events::{
        data::prelude::{
            AccountEventSet, AssetDefinitionEventFilter, AssetEventSet, DomainEventFilter,
            PeerEventFilter,
        },
        execute_trigger::ExecuteTriggerEventFilter,
        pipeline::{BlockEventFilter, PipelineEventFilterBox},
        time::Schedule,
    },
};
use std::{borrow::Cow, fmt::Write as _};

/// The times of the test `only_the_triggers_that_can_run_are_named` in `iroha_core`.
const TIME: u64 = 1_797_979_802_571;
const EARLIER: u64 = TIME - 1;

fn definition(last: u8) -> AssetDefinitionId {
    let bytes = [
        1, 2, 3, 4, 5, 6, 0x40, 8, 0x80, 10, 11, 12, 13, 14, 15, last,
    ];
    AssetDefinitionId::from_uuid_bytes(bytes).unwrap()
}

/// One stored action with its store and its ID.
struct Row {
    store: &'static str,
    id: &'static str,
    filter: String,
    executable: &'static str,
    repeats: &'static str,
    retry: String,
    metadata: &'static str,
}

impl Row {
    fn new(store: &'static str, id: &'static str, filter: String) -> Self {
        Self {
            store,
            id,
            filter,
            executable: r#"{"Instructions":[]}"#,
            repeats: r#"{"Indefinitely":null}"#,
            retry: "null".to_owned(),
            metadata: if store == "data_triggers" {
                r#"{"__data_scope_authorization_v1":0}"#
            } else {
                "{}"
            },
        }
    }

    fn time(id: &'static str, start_ms: u64, period_ms: Option<u64>) -> Self {
        let schedule = ExecutionTime::Schedule(Schedule {
            start_ms,
            period_ms,
        });
        let filter = json::to_json(&TimeEventFilter(schedule)).unwrap();
        Self::new("time_triggers", id, filter)
    }

    fn blocks(id: &'static str) -> Self {
        let filter = PipelineEventFilterBox::from(BlockEventFilter::new());
        Self::new("pipeline_triggers", id, json::to_json(&filter).unwrap())
    }

    fn data(id: &'static str, filter: &RetiredData) -> Self {
        Self::new("data_triggers", id, framed(filter))
    }

    fn off(mut self) -> Self {
        self.metadata = if self.store == "data_triggers" {
            r#"{"__data_scope_authorization_v1":0,"__enabled":false}"#
        } else {
            r#"{"__enabled":false}"#
        };
        self
    }

    fn text(&self, owner: &str) -> String {
        format!(
            r#""{}":{{"executable":{},"repeats":{},"authority":"{owner}","filter":{},"retry_policy":null,"retry_state":{},"metadata":{}}}"#,
            self.id, self.executable, self.repeats, self.filter, self.retry, self.metadata
        )
    }
}

/// The report about a State whose only triggers are `rows`.
fn report(rows: &[Row], owner: &str, addresses: &Map) -> Result<Vec<String>, Refusal> {
    let mut triggers = "{".to_owned();
    for store in [
        "data_triggers",
        "pipeline_triggers",
        "time_triggers",
        "by_call_triggers",
    ] {
        let mut held: Vec<_> = rows.iter().filter(|row| row.store == store).collect();
        // The order of the old store.
        held.sort_unstable_by_key(|row| row.id);
        let held: Vec<String> = held.iter().map(|row| row.text(owner)).collect();
        // The row before the newest block can never run again.
        let undo = Row::time("undone", TIME, None).text(owner);
        let undo = if store == "time_triggers" {
            undo.replacen(":{", r#":{"value":{"#, 1) + "}"
        } else {
            String::new()
        };
        write!(
            triggers,
            r#""{store}":{{"revert":{{{undo}}},"blocks":{{{}}}}},"#,
            held.join(",")
        )
        .unwrap();
    }
    triggers.push_str(r#""ids":{"revert":{},"blocks":{}},"contracts":{"revert":{},"blocks":{}}}"#);
    let parameters = format!(
        r#"{{"revert":null,"blocks":{{"custom":{{"root_fees_v1":{{"payload":{{"fee_asset_id":{}}}}}}}}}}}"#,
        json::to_json(&definition(16)).unwrap()
    );
    let tip = format!(
        r#"{{"revert":{{"value":{{"creation_time_ms":1}}}},"blocks":{{"creation_time_ms":{TIME}}}}}"#
    );
    lines(
        &Parts::from([("native_execution_tip", Cow::Owned(tip))]),
        &Parts::from([
            ("triggers", Cow::Owned(triggers)),
            ("parameters", Cow::Owned(parameters)),
        ]),
        addresses,
    )
}

/// `past`, `off_due`, `off_blocks`, `due` and `blocks` are the cases of
/// `only_the_triggers_that_can_run_are_named` in `iroha_core`. Both tests must give the same
/// answers.
#[test]
fn only_a_trigger_that_can_act_in_the_new_blocks_is_named() {
    let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let mut addresses = Map::new();
    let (_, owner, _) = known(41, &mut addresses);
    let call = json::to_json(&ExecuteTriggerEventFilter::new()).unwrap();
    let mut quiet = vec![
        Row::time("past", EARLIER, None),
        Row::time("off_due", EARLIER, Some(1_000)).off(),
        Row::blocks("off_blocks").off(),
        Row::new("by_call_triggers", "called", call),
    ];
    let mut used_up = Row::time("used_up", TIME, None);
    used_up.repeats = r#"{"Exactly":0}"#;
    let mut malformed = Row::blocks("malformed");
    malformed.metadata = r#"{"__enabled":"yes"}"#;
    // It would run at every block, but it stays in the archive.
    let mut left_behind = Row::blocks("left_behind");
    left_behind.executable = r#"{"Other":[]}"#;
    quiet.extend([used_up, malformed, left_behind]);
    assert_eq!(
        report(&quiet, &owner, &addresses).unwrap(),
        ["trigger_can_act_in_the_new_blocks none"]
    );

    let mut again = Row::time("again", EARLIER, None);
    again.retry = json::to_json(&TimeTriggerRetryState {
        retries_used: 1,
        next_retry_at_ms: TIME,
    })
    .unwrap();
    let mut numbered = Row::blocks("numbered");
    numbered.metadata = r#"{"__enabled":1}"#;
    let commit = json::to_json(&TimeEventFilter(ExecutionTime::PreCommit)).unwrap();
    quiet.extend([
        Row::time("due", TIME, None),
        Row::time("each_second", EARLIER, Some(1_000)),
        Row::new("time_triggers", "each_commit", commit),
        again,
        Row::blocks("blocks"),
        numbered,
    ]);
    let line = |id: &str, store: &str, kind: &str| {
        format!(
            "trigger_can_act_in_the_new_blocks trigger={id} store={store} owner={owner} kind={kind}"
        )
    };
    assert_eq!(
        report(&quiet, &owner, &addresses).unwrap(),
        [
            line("blocks", "pipeline_triggers", "pipeline"),
            line("numbered", "pipeline_triggers", "pipeline"),
            line("again", "time_triggers", "time"),
            line("due", "time_triggers", "time"),
            line("each_commit", "time_triggers", "pre-commit"),
            line("each_second", "time_triggers", "time"),
        ]
    );
}

fn asset(
    id_matcher: Option<(&AccountController, AssetDefinitionId)>,
    asset_definition_matcher: Option<AssetDefinitionId>,
    event_set: AssetEventSet,
) -> RetiredData {
    RetiredData::Asset(RetiredAssetFilter {
        id_matcher: id_matcher.map(|(account, definition)| RetiredAsset {
            account: account.clone(),
            definition,
            scope: AssetBalanceScope::Global,
        }),
        asset_definition_matcher,
        transfer_source_account_matcher: None,
        transfer_destination_account_matcher: None,
        event_set,
    })
}

/// The two transactions write a log entry and burn their fee. So only the fee asset counts.
#[test]
fn only_a_data_trigger_that_the_fee_can_fire_is_named() {
    let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let mut addresses = Map::new();
    let (watcher, owner, _) = known(41, &mut addresses);
    // Nobody registered this account. Its filter is read as every other one.
    let (stranger, literal, _) = known(42, &mut Map::new());
    let (fee, other) = (|| definition(16), || definition(17));
    let all = AssetEventSet::all;
    let domain = "shop.universal";
    let of_domain =
        DomainEventFilter::new().for_domain(DomainId::parse_fully_qualified(domain).unwrap());
    let account = RetiredAccountFilter {
        id_matcher: Some(watcher.clone()),
        event_set: AccountEventSet::all(),
    };
    let mut rows = vec![
        // What the two captured triggers of the State at 22,508 watch: another asset.
        Row::data(
            "other_asset",
            &asset(Some((&watcher, other())), None, all()),
        ),
        Row::data("other_supply", &asset(None, Some(other()), all())),
        Row::data(
            "transfers",
            &asset(None, Some(fee()), AssetEventSet::Transferred),
        ),
        Row::data("account", &RetiredData::Account(account)),
        Row::data("peers", &RetiredData::Peer(PeerEventFilter::new())),
        Row::data("off_any", &RetiredData::Any).off(),
    ];
    assert_eq!(
        report(&rows, &owner, &addresses).unwrap(),
        ["trigger_can_act_in_the_new_blocks none"]
    );

    let supply = AssetDefinitionEventFilter::new().for_asset_definition(fee());
    let mut unreadable = Row::data("unreadable", &RetiredData::Any);
    unreadable.filter = "\"text\"".to_owned();
    // An ordinary one stays in the archive. One of genesis refuses the conversion, and then the
    // report looks at every trigger.
    rows.push(unreadable);
    assert_eq!(
        report(&rows, &owner, &addresses).unwrap(),
        ["trigger_can_act_in_the_new_blocks none"]
    );
    let mut unreadable = rows.pop().unwrap();
    unreadable.metadata = r#"{"__data_scope_authorization_v1":0,"__registered_block_height":1}"#;
    rows.extend([
        Row::data("any", &RetiredData::Any),
        Row::data("balances", &asset(None, Some(fee()), all())),
        Row::data("payer", &asset(Some((&watcher, fee())), None, all())),
        Row::data("stranger", &asset(Some((&stranger, fee())), None, all())),
        Row::data("domain", &RetiredData::Domain(of_domain)),
        Row::data("supply", &RetiredData::AssetDefinition(supply)),
        unreadable,
    ]);
    let line = |id: &str, end: &str| {
        format!(
            "trigger_can_act_in_the_new_blocks trigger={id} store=data_triggers owner={owner} {end}"
        )
    };
    assert_eq!(
        report(&rows, &owner, &addresses).unwrap(),
        [
            line("any", "kind=data"),
            line("balances", "kind=data"),
            line(
                "domain",
                &format!("kind=data only_if_the_fee_asset_is_in={domain}")
            ),
            line(
                "payer",
                &format!("kind=data only_if_the_fee_is_paid_by={owner}")
            ),
            line(
                "stranger",
                &format!("kind=data only_if_the_fee_is_paid_by={literal}")
            ),
            line("supply", "kind=data"),
            line("unreadable", "kind=unreadable(889)"),
        ]
    );
}

/// Without the time of A or the fee asset there is no answer, so the report does not say "none".
#[test]
fn a_state_without_its_time_or_its_fee_asset_gives_no_report() {
    let none = || Parts::new();
    let tip = || {
        Parts::from([(
            "native_execution_tip",
            Cow::Borrowed(r#"{"revert":null,"blocks":{"creation_time_ms":1}}"#),
        )])
    };
    let refused = |state: Parts<'_>, world: Parts<'_>| {
        assert_eq!(lines(&state, &world, &Map::new()), Err(Refusal::from(889)));
    };
    refused(none(), none());
    refused(tip(), none());
    let empty = r#"{"revert":null,"blocks":{"custom":{}}}"#;
    refused(tip(), Parts::from([("parameters", Cow::Borrowed(empty))]));
}

/// The report about a captured old State. `TAIRA_CUT_SNAPSHOT` is its folder.
#[test]
#[ignore = "needs the private captured State"]
fn the_captured_state_gives_a_report() {
    let _network = ChainDiscriminantGuard::enter(TAIRA_DISCRIMINANT);
    let folder = std::env::var("TAIRA_CUT_SNAPSHOT").expect("set TAIRA_CUT_SNAPSHOT");
    let path = std::path::Path::new(&folder).join("snapshot.data");
    let snapshot = std::fs::read_to_string(path).unwrap();
    let state = reconstruct::parts(&snapshot).unwrap();
    let world = reconstruct::parts(&state["world"]).unwrap();
    let addresses = reconstruct::source_accounts(&world).unwrap().addresses;
    let lines = lines(&state, &world, &addresses).unwrap();
    println!("{}", lines.join("\n"));
    assert_eq!(lines, ["trigger_can_act_in_the_new_blocks none"]);

    // The report leaves out a trigger that stays in the archive, so it does not show that every
    // one goes on. This does, for the triggers after A and for those before it.
    let raw = &*world["triggers"];
    let mut count = 0;
    rows(raw, |_, current, _, _| {
        count += usize::from(current);
        Ok(())
    })
    .unwrap();
    assert_eq!(count, 3, "the captured State has three triggers");
    let left: Vec<_> = converted(raw, &addresses)
        .unwrap()
        .1
        .iter()
        .map(|row| format!("{} undo={}: {}", row.key, row.undo, row.why))
        .collect();
    assert!(
        left.is_empty(),
        "these triggers stay in the archive:\n{}",
        left.join("\n")
    );
}
