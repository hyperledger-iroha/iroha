//! Every account setting once in the old form, and every kind of text that is refused.

use super::{
    super::template::{
        CUSTODY, FAUCET, OPERATOR, account, address_table, all_accounts, renewed_text,
    },
    *,
};

fn table() -> Addresses {
    Addresses::parse(&address_table()).unwrap()
}

fn text_of<T>(result: io::Result<T>) -> String {
    let text = result.err().expect("a refusal").to_string();
    for literal in all_accounts().concat() {
        assert!(!text.contains(&literal), "{text}");
    }
    text
}

/// An address without its last symbol.
fn shorter(text: &str) -> String {
    let mut text = text.to_owned();
    text.pop();
    text
}

/// A file with one setting. `[]` in its name is a list with one entry.
fn one(path: &str, value: &str) -> toml::Table {
    let value = path
        .rsplit('.')
        .fold(toml::Value::from(value), |value, part| {
            if part == "[]" {
                vec![value].into()
            } else {
                // A name that the operator chose can be anything.
                let part = if part == "*" { "Any Name" } else { part };
                toml::Table::from_iter([(part.to_owned(), value)]).into()
            }
        });
    value.as_table().unwrap().clone()
}

/// What a setting of this kind holds for one account.
fn value_of(path: &str, account: &str) -> String {
    if path.ends_with("program_id") {
        format!("{account}/test_sponsor")
    } else if path.ends_with("_json") {
        format!(r#"{{"sponsor":{{"program":"{account}/test_sponsor","revision":1}}}}"#)
    } else {
        account.to_owned()
    }
}

#[test]
fn every_account_setting_gets_the_new_text_and_is_named_without_a_table() {
    let addresses = table();
    let other = Addresses::parse(&format!(
        "{TABLE_HEADER}{}\t{}\tsingle\n",
        OPERATOR[0], OPERATOR[1]
    ))
    .unwrap();
    for seed in [FAUCET, CUSTODY] {
        let [old, new] = account(seed);
        for path in ACCOUNTS {
            let name = path.replace(".[]", "[]");
            let [before, after] = [&old, &new].map(|text| one(path, &value_of(path, text)));
            assert_eq!(
                converted(&before, Some(&addresses)).unwrap(),
                after,
                "{path}"
            );
            assert_eq!(
                text_of(converted(&before, None)),
                format!(
                    "accounts are in the form of the old release; name the converter's table with --addresses: {name}"
                )
            );
            assert_eq!(
                text_of(converted(&before, Some(&other))),
                format!("the address table does not have the account in this setting: {name}")
            );
            // A setting in the new form needs no table, and a table does not change it.
            assert_eq!(converted(&after, None).unwrap(), after);
            assert_eq!(converted(&after, Some(&addresses)).unwrap(), after);
            assert_eq!(survey(&before), format!("{SURVEY_HEADER}\nold {name}\n"));
            assert_eq!(survey(&after), format!("{SURVEY_HEADER}\nnew {name}\n"));
            assert_eq!(changes(&before, &after), [format!("changed {name}")]);
            assert_eq!(old_addresses(&before), BTreeSet::from([old.clone()]));
            assert!(old_addresses(&after).is_empty());
        }
    }
}

#[test]
fn an_address_that_is_damaged_foreign_or_elsewhere_is_refused_by_the_name_of_its_setting() {
    let addresses = table();
    let [old, new] = account(FAUCET);
    let unreadable = "an address is damaged or belongs to another network: torii.faucet.authority";
    for text in [
        shorter(&old),
        shorter(&new),
        // A new address of the SORA mainnet.
        "soraQﾌSﾚtｺ4ﾈﾎｹｦﾗｸﾋﾓQLWNa8ﾜﾜcUcXﾙﾈyzEｱｺﾘdﾁNﾈYcﾑﾄAﾆLｾｽfﾒｹ3joヰ2sNy5C52HK".to_owned(),
        // A piece of an address.
        old.chars().take(30).collect(),
        format!("{old}{old}"),
    ] {
        let file = one("torii.faucet.authority", &text);
        assert_eq!(text_of(converted(&file, Some(&addresses))), unreadable);
        assert_eq!(text_of(converted(&file, None)), unreadable);
    }
    // An old address of the SORA mainnet is an old address, but not one of this table.
    let foreign = "sorauﾛ1NkﾍﾒRAﾌﾎzLsﾉaPg53ﾊﾐp6SﾏﾅﾏcgNJsﾇzkjﾃUｽAﾗMUUXV1";
    assert_eq!(
        text_of(converted(
            &one("torii.faucet.authority", foreign),
            Some(&addresses)
        )),
        "the address table does not have the account in this setting: torii.faucet.authority"
    );
    // Unrecognized settings, including retired staking fields, cannot supply accounts.
    let elsewhere = "an address of the old release stands where no account is expected: ";
    for path in [
        "torii.faucet.note",
        "network.peers.[]",
        "torii.*.authority",
        "nexus.staking.stake_escrow_account_id",
        "nexus.staking.slash_sink_account_id",
    ] {
        let file = one(path, &format!("see {old}, please"));
        let name = path.replace(".[]", "[]");
        assert_eq!(
            text_of(converted(&file, Some(&addresses))),
            format!("{elsewhere}{name}")
        );
        assert_eq!(survey(&file), format!("{SURVEY_HEADER}\nunlisted {name}\n"));
    }
    let mut file = one("torii.faucet.authority", &new);
    file.insert(old, "x".into());
    assert_eq!(
        text_of(converted(&file, Some(&addresses))),
        format!("{elsewhere}*")
    );
    // Text that only looks strange is no address.
    for text in ["*@sandbox", "ed0120", "ﾛｲﾄ", "", &"ab".repeat(60)] {
        let file = one("torii.cors.note", text);
        assert_eq!(converted(&file, None).unwrap(), file);
        assert_eq!(survey(&file), format!("{SURVEY_HEADER}\n"));
    }
    assert_eq!(
        survey(&one(
            "nexus.routing_policy.rules.[].matcher.account",
            "*@sandbox"
        )),
        format!("{SURVEY_HEADER}\nother nexus.routing_policy.rules[].matcher.account\n")
    );
    for path in CHANGED {
        assert_eq!(
            survey(&one(path, "x")),
            format!("{SURVEY_HEADER}\nchanged {path}\n")
        );
    }
}

#[test]
fn only_a_table_of_the_converter_is_taken() {
    let text = address_table();
    let table = Addresses::parse(&text).unwrap();
    assert_eq!(table.new.len(), all_accounts().len());
    assert_eq!(table.digest(), <[u8; 32]>::from(Sha256::digest(&text)));
    let no_table = "the address table is not one that the converter writes";
    for wrong in [
        "",
        TABLE_HEADER,
        text.trim_end(),
        text.trim_start_matches("old\t"),
        &text.replace("old\tnew", "new\told"),
    ] {
        assert_eq!(text_of(Addresses::parse(wrong)), no_table);
    }
    let rows: Vec<_> = text.lines().collect();
    let [old, new] = account(FAUCET);
    let line = |wrong: &str| {
        let text = format!("{TABLE_HEADER}{}\n{wrong}\n{}\n", rows[1], rows[2]);
        assert_eq!(
            text_of(Addresses::parse(&text)),
            "line 3 of the address table is not one that the converter writes, or it repeats an address",
            "{wrong}"
        );
    };
    line("");
    line(rows[1]);
    line(&format!("{old}\t{new}"));
    line(&format!("{old}\t{new}\tprotocol"));
    line(&format!("{old}\t{new}\tsingle\t"));
    line(&format!("{new}\t{old}\tsingle"));
    line(&format!("{old}\t{old}\tsingle"));
    line(&format!("{old}x\t{new}\tsingle"));
    // Two old addresses with one new text.
    let taken = rows[1].split('\t').nth(1).unwrap();
    line(&format!("{old}\t{taken}\tsingle"));

    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("addresses.tsv");
    assert_eq!(
        text_of(Addresses::read(&path)),
        "the address table is missing"
    );
    fs::write(&path, &text).unwrap();
    assert_eq!(Addresses::read(&path).unwrap().new, table.new);
}

#[test]
fn a_text_changes_only_in_its_addresses_and_the_old_frame_limits() {
    let [old, _] = account(FAUCET);
    let program = format!("{}/test_sponsor", OPERATOR[0]);
    let text = format!(
        "# {old} stays in a comment\n[torii.faucet]   # odd\nauthority   =   '{old}'  # {old}\n\
         note = \"\"\"\n# no comment \\\"\n\"\"\"\n\
         [network]\nmax_frame_bytes = 23068700 # gone\nmax_frame_bytes_block_sync=23068672\n\
         # kept\nmax_frame_bytes_tx_gossip = 13631488\np2p_queue_cap_low = 32768\n\
         [soracloud_runtime.submission]\nfee_program_id = \"\"\"{program}\"\"\"\n\
         [gov.sorafs_telemetry]\nsubmitters = [\"{old}\", # {old}\n  '{program}']"
    );
    let expected = [
        "max_frame_bytes = 23068700 # gone\n",
        "max_frame_bytes_block_sync=23068672\n",
        "max_frame_bytes_tx_gossip = 13631488\n",
    ]
    .into_iter()
    .fold(renewed_text(&text), |text, line| text.replace(line, ""));
    // The plain replacement of the test also changes the comments. The command does not.
    let new = &account(FAUCET)[1];
    let expected = expected
        .replace(&format!("# {new} stays"), &format!("# {old} stays"))
        .replace(&format!("  # {new}\n"), &format!("  # {old}\n"))
        .replace(&format!(", # {new}\n"), &format!(", # {old}\n"));
    for ending in ["\n", "\r\n"] {
        let [text, expected] = [&text, &expected].map(|text| text.replace('\n', ending));
        let done = renewed(&text, Some(&table())).unwrap();
        assert_eq!(*done, expected);
        assert_eq!(*renewed(&done, Some(&table())).unwrap(), expected);
        assert_eq!(*renewed(&done, None).unwrap(), expected);
        assert_eq!(
            text_of(renewed(&text, None)),
            "accounts are in the form of the old release; name the converter's table with --addresses: \
             gov.sorafs_telemetry.submitters[], soracloud_runtime.submission.fee_program_id, \
             torii.faucet.authority"
        );
    }
    // Another limit needs a decision. The last check looks at it.
    let other = "[network]\nmax_frame_bytes = 23068701\nmax_frame_bytes_block_sync = 1\n";
    assert_eq!(*renewed(other, Some(&table())).unwrap(), other);
    // Each line goes on its own, also beside a larger limit that somebody chose.
    let chosen = "max_frame_bytes = 40000000\n";
    let text = format!("[network]\n{chosen}max_frame_bytes_block_sync = 23068672\n");
    assert_eq!(
        *renewed(&text, None).unwrap(),
        format!("[network]\n{chosen}")
    );

    // The TOML parser reads this as the address, but the text does not have it.
    let first = old.chars().find(|letter| !letter.is_ascii()).unwrap();
    let escape = format!("\\u{:04X}", u32::from(first));
    let escaped = old.replacen(first, &escape, 1);
    let escaped = format!("[torii.faucet]\nauthority = \"{escaped}\"\n");
    assert_eq!(
        text_of(renewed(&escaped, Some(&table()))),
        "an address cannot be replaced in the text without changing another setting; it may be written with escapes"
    );
}

#[test]
fn a_new_address_that_the_table_does_not_have_is_named() {
    let addresses = table();
    let [_, known] = account(FAUCET);
    let [_, stranger] = account(77);
    let name = "torii.faucet.authority";
    assert!(addresses.strangers(&one(name, &known)).is_empty());
    assert_eq!(
        addresses.strangers(&one(name, &stranger)),
        BTreeSet::from([name.to_owned()])
    );
    assert!(addresses.has_stranger(&format!("{{\"validator\":\"{stranger}\"}}")));
    assert!(!addresses.has_stranger(&format!("{known}, {}", account(FAUCET)[0])));
}

#[test]
fn a_manifest_gets_the_new_addresses_or_is_refused() {
    let [old, _] = account(FAUCET);
    let text = format!(
        "{{\"lane\":\"sandbox\", \"validators\": [\n {{\"validator\":\"{old}\",\"peer_id\":\"ea01\"}},\
         {{\"validator\":\"{}\"}}]}}\n",
        OPERATOR[0]
    );
    let new = table().convert_manifest(&text).unwrap();
    assert_eq!(new, renewed_text(&text));
    assert_eq!(table().convert_manifest(&new).unwrap(), new);
    assert_eq!(old_words(&text), [old.clone(), OPERATOR[0].to_owned()]);
    assert!(old_words(&new).is_empty());

    assert_eq!(text_of(table().convert_manifest("{")), "it is no JSON");
    let unknown = "it holds an address that is not in the address table or cannot be read";
    let stranger = &account(77)[0];
    let first = old.chars().find(|letter| !letter.is_ascii()).unwrap();
    let escape = format!("\\u{:04x}", u32::from(first));
    for wrong in [
        text.replace(&old, stranger),
        text.replace("\"peer_id\"", &format!("\"{stranger}\"")),
        text.replace(&old, &old.replacen(first, &escape, 1)),
        text.replace(&old, &shorter(&old)),
    ] {
        assert_eq!(text_of(table().convert_manifest(&wrong)), unknown);
    }
}
