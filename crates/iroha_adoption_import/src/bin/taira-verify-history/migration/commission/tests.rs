use super::*;
use iroha_adoption_import::taira_cut::{
    CHOICES_DOMAIN, RunBlock, SignedList, check_committee as committee,
    replaced::{EVIDENCE_FILE, FOLDER, Link},
};
use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair, SignatureOf};
use iroha_data_model::{
    Level, NetworkId,
    account::AccountId,
    block::{BlockExecutionContextBundle, BlockHeader, BlockPayload, BlockSignature, SignedBlock},
    isi::Log,
    sumeragi_finality::taira_history::migration::{FOUNDATION_BLOCK, FOUNDATION_HEIGHT},
    sumeragi_lanes::SumeragiLaneMergeSection,
    transaction::{FeePaymentIntent, SignedTransaction, TransactionBuilder},
};
use std::{num::NonZeroU64, time::Duration};

/// The former names, so that the tests still say what they check.
type Review = Choices;
const APPROVAL: &[u8] = CHOICES_DOMAIN;

fn verify(review: &Review, signatures: &[Signature; 4]) -> Result<()> {
    Ok(review.verify(signatures)?)
}

/// Synthetic rows in the two signed lists, one for each name.
fn signed_rows(triggers: &[&str], rules: &[&str]) -> [List; 2] {
    let list = |part, table, names: &[&str]| {
        let rows = names.iter().map(|name| lists::Row {
            line: format!("address=synthetic {name}"),
            table,
            reason: "a synthetic effect",
            owners: vec![lists::tests::address(6)],
            sum: None,
            named_by_others: false,
            kept: None,
        });
        List::new(part, rows.collect()).unwrap()
    };
    [
        list(&disposition::TRIGGERS, "data_triggers", triggers),
        list(&disposition::RULES, "fee_sponsor_program_revisions", rules),
    ]
}

/// The lists behind the digests of [`example`].
fn example_rows() -> [List; 2] {
    signed_rows(&["trigger=watch"], &["sponsor=payer"])
}

pub(super) fn example() -> (Review, [KeyPair; 4]) {
    let [refused_triggers, stopped_sponsorships] = example_rows();
    let keys =
        std::array::from_fn(|i| KeyPair::from_seed(vec![i as u8 + 1; 32], Algorithm::BlsNormal));
    let source = Cut {
        network: TAIRA_NETWORK_ID_V1,
        foundation_height: FOUNDATION_HEIGHT,
        foundation_block: FOUNDATION_BLOCK,
        height: 6001,
        block: [1; 32],
        result: [2; 32],
        consensus: [3; 32],
        execution_world: [4; 32],
        post_state: [5; 32],
        snapshot_sha256: [6; 32],
        npos_sha256: [7; 32],
        history: [[8; 32]; 4],
        committee: keys.each_ref().map(|key| key.public_key().clone()),
    };
    let lanes = lanes::tests::example();
    let carried = CarriedState {
        source_snapshot: [6; 32],
        converted_state: [13; 32],
        published_source: [10; 32],
        monetary_rows: [11; 32],
        external_index: [8; 32],
        external_receipts: [8; 32],
        all_index: [8; 32],
        all_receipts: [8; 32],
        obligations: [12; 32],
    };
    (
        Review {
            source,
            chain: TAIRA_CHAIN_ID_V1.to_owned(),
            carried,
            runtime_certificate_sha256: [16; 32],
            release_sha256: sha(&release::example(21, 22, 5)),
            dispositions_sha256: [18; 32],
            refused_triggers: refused_triggers.signed(),
            stopped_sponsorships: stopped_sponsorships.signed(),
            lanes_sha256: sha(&lanes::encode(&lanes, 6001).unwrap()),
            lanes,
            reservations: ReservationTable {
                count: 87,
                sha256: [19; 32],
            },
            accepted_offline_remainders: Vec::new(),
            transactions: [[22; 32], [23; 32]],
            evidence: sha(&evidence::example(&release::example(21, 22, 5))),
            replaces: [0; 32],
        },
        keys,
    )
}

#[test]
fn exact_approval_roster_and_separate_domain() {
    let (mut review, keys) = example();
    let frame = norito::encode_canonical_with_prefix(&review, APPROVAL).unwrap();
    let sign = |bytes: &[u8]| {
        keys.each_ref()
            .map(|key| Signature::new(key.private_key(), bytes))
    };
    let signatures = sign(&frame);
    verify(&review, &signatures).unwrap();
    assert!(verify(&review, &sign(&norito::encode_canonical(&review).unwrap())).is_err());
    for index in 0..4 {
        let mut wrong = signatures.clone();
        wrong.swap(index, (index + 1) % 4);
        assert!(verify(&review, &wrong).is_err());
    }
    // The approval covers the treatment of every original contract.
    review.dispositions_sha256[0] ^= 1;
    assert!(verify(&review, &signatures).is_err());
    review.dispositions_sha256[0] ^= 1;
    verify(&review, &signatures).unwrap();
    // It also covers the number and the digest of the rows about every trigger that a refused
    // contract blocks, and about every sponsor rule that ends.
    let changes: [fn(&mut Review) -> &mut SignedList; 2] = [
        |review| &mut review.refused_triggers,
        |review| &mut review.stopped_sponsorships,
    ];
    for list in changes {
        list(&mut review).count += 1;
        assert!(verify(&review, &signatures).is_err());
        list(&mut review).count -= 1;
        list(&mut review).sha256[0] ^= 1;
        assert!(verify(&review, &signatures).is_err());
        list(&mut review).sha256[0] ^= 1;
        verify(&review, &signatures).unwrap();
    }
    review.source.committee[3] = review.source.committee[0].clone();
    assert!(committee(&review.source.committee).is_err());
    review.source.committee[3] = KeyPair::from_seed(vec![99; 32], Algorithm::Ed25519)
        .public_key()
        .clone();
    assert!(committee(&review.source.committee).is_err());
}

#[test]
fn changing_the_release_cut_escrow_or_output_invalidates_approval() {
    let (review, keys) = example();
    let frame = norito::encode_canonical_with_prefix(&review, APPROVAL).unwrap();
    let signatures = keys
        .each_ref()
        .map(|key| Signature::new(key.private_key(), &frame));
    let record = SignedChoices::assemble(review, signatures)
        .unwrap()
        .to_bytes()
        .unwrap();
    let restored = SignedChoices::open(&record).unwrap();
    assert_eq!(restored.to_bytes().unwrap(), record);
    let (mut review, signatures) = (restored.choices().clone(), restored.signatures().clone());
    verify(&review, &signatures).unwrap();
    // The converted State and its root are the output that exists before the run. A+1 belongs
    // to operation 4. That its signatures cover the hash of A+1 is shown in the data model, by
    // `an_a_plus_1_of_another_run_is_not_covered_by_the_signatures`.
    macro_rules! change {
        ($($field:ident).+) => {{
            review.$($field).+[0]^=1;
            assert!(verify(&review,&signatures).is_err());
            review.$($field).+[0]^=1;
        }}
    }
    change!(source.block);
    change!(source.npos_sha256);
    change!(source.snapshot_sha256);
    change!(runtime_certificate_sha256);
    change!(release_sha256);
    change!(evidence);
    change!(replaces);
    change!(lanes_sha256);
    change!(reservations.sha256);
    change!(carried.obligations);
    change!(carried.all_receipts);
    change!(carried.monetary_rows);
    change!(carried.converted_state);
    change!(carried.published_source);
    for transaction in 0..2 {
        review.transactions[transaction][0] ^= 1;
        assert!(verify(&review, &signatures).is_err());
        review.transactions[transaction][0] ^= 1;
    }
    verify(&review, &signatures).unwrap();
}

#[test]
fn an_approval_without_the_continuing_lanes_is_refused() {
    let (mut review, keys) = example();
    let refused = |review: &Review, reason: &str| {
        let message = norito::encode_canonical_with_prefix(review, APPROVAL).unwrap();
        let signatures = keys
            .each_ref()
            .map(|key| Signature::new(key.private_key(), &message));
        let error = verify(review, &signatures).unwrap_err().to_string();
        assert!(error.contains(reason), "{error}");
    };
    let rows = std::mem::take(&mut review.lanes);
    refused(&review, "not bound yet");
    // The digest and the readable rows must say the same.
    review.lanes = rows;
    lanes::tests::change(&mut review.lanes);
    refused(&review, "differs from their rows");
}

#[test]
fn a_validator_reads_what_the_signature_covers() {
    let (mut review, _) = example();
    let release = release::example(21, 22, 5);
    let checked = checked(&release);
    review.release_sha256 = sha(&release);
    review.transactions = checked.each_ref().map(|one| one.sha256);
    let message = norito::encode_canonical_with_prefix(&review, APPROVAL).unwrap();
    let money = "Offline money      all of it is back on the ledger.".to_owned();
    let counted = "balances=4391 permissions=24711".to_owned();
    let mut target = target(&review);
    target.treatment.counts = "originals=3 refused=1".to_owned();
    target.money.lines = vec![money.clone()];
    let known = lists::tests::known(&[]);
    // The five lists in their order, with one empty line between two.
    let listed = target.lists().map(|list| list.page(&known).join("\n"));
    let numbers = target.lists().map(List::numbers);
    let mut chosen = Chosen {
        known,
        allowed: allowed(&[(21, review.transactions)]),
        choices: review,
        target,
        transactions: checked,
        compared: vec![counted.clone()],
        not_run: vec!["  not-run race no machine".to_owned()],
        changes: Vec::new(),
    };
    let text = explain(&chosen, &release, &message).unwrap();
    // The page begins with its own first line and exactly the lines of the seat signer. The next
    // thing that a reader sees is what nobody tested.
    let signer = chosen.choices.lines().join("\n");
    let head = format!(
        "taira-page:v1 purpose=release network={} request={}\n{signer}\n\nThe people who tested \
         these programs state that this did not run:\n  not-run race no machine\nThe complete list \
         is the file runtime-qualification.evidence.\n\nOperation 2: ",
        hex::encode(TAIRA_NETWORK_ID_V1),
        hex::encode(sha(&message)),
    );
    assert!(text.starts_with(&head), "{text}");
    assert!(!text.contains("REPLACE EARLIER") && !text.contains("OLD BLOCK"));
    let review = &chosen.choices;
    let [first, second] = &chosen.transactions;
    for part in [
        first.lines(Position::First).join("\n"),
        second.lines(Position::Second).join("\n"),
        hex::encode(Sha256::digest(&message)),
        hex::encode(review.carried.converted_state),
        hex::encode(review.carried.published_source),
        hex::encode(review.runtime_certificate_sha256),
        hex::encode(review.reservations.sha256),
        hex::encode(review.transactions[0]),
        hex::encode(review.transactions[1]),
        format!("\n{money}\n\n{}\n\nTransaction", listed.join("\n\n")),
        format!(
            "\n{}\n\nThe release descriptor names:",
            transactions::deadline(&chosen.transactions)
        ),
        format!("This seat compared the old and the converted State at A:\n  {counted}\n"),
        hex::encode(review.dispositions_sha256),
        hex::encode([21; 32]),
        hex::encode([22; 32]),
        hex::encode(review.lanes_sha256),
        "originals=3 refused=1".to_owned(),
        "    table=data_triggers rows=1 owners=1 reason=\"a synthetic effect\"\n".to_owned(),
        hex::encode(review.refused_triggers.sha256),
        hex::encode(review.stopped_sponsorships.sha256),
        "4 CERTIFIED TRANSACTIONS WERE NEVER EXECUTED".to_owned(),
        format!("  source commit    {}\n", "1".repeat(40)),
        format!("  source tree      {}\n", "2".repeat(40)),
        format!("  commit signed by {}\n", "A".repeat(40)),
        format!("  seat signer      {}\n", hex::encode([12; 32])),
        format!("  run program      {}\n", hex::encode([13; 32])),
        format!("  State converter  {}\n", hex::encode([14; 32])),
        format!("  transactions     {}\n", hex::encode([15; 32])),
        "  built without test fixtures: yes\n".to_owned(),
    ] {
        assert!(text.contains(&part), "{part}");
    }
    // Each list has its numbers and its file. The numbers of the two signed ones are those that
    // the seat signer shows.
    for (number, file) in numbers.iter().zip([
        "returned-stakes.txt",
        "archived-proposals.txt",
        "archived-rows.txt",
        "refused-triggers.txt",
        "stopped-sponsor-rules.txt",
    ]) {
        let lines = format!("\n  In numbers: {number}\n  Complete list: {file}\n");
        assert_eq!(text.matches(&lines).count(), 1, "{lines}");
    }
    for (signed, name) in [
        (review.refused_triggers, "refused_triggers"),
        (review.stopped_sponsorships, "stopped_sponsor_rules"),
    ] {
        let digest = hex::encode(signed.sha256);
        assert!(signer.contains(&digest));
        assert!(text.contains(&format!("{name}=1 {name}_sha256={digest}\n")));
    }
    // The cut comes first, then the lanes, before anything else.
    assert!(signer.starts_with(&format!(
        "Last old block (A)  height 6001\n                    hash   {}\n\nReplaces choices    \
         none, these are the first\n\nLanes that continue",
        hex::encode(review.source.block)
    )));
    let [refused_triggers, stopped_sponsorships] = signed_rows(&[], &[]);
    chosen.target.treatment.refused_triggers = refused_triggers;
    chosen.target.treatment.stopped_sponsorships = stopped_sponsorships;
    let text = explain(&chosen, &release, &message).unwrap();
    assert!(text.contains("\n  None. No trigger calls a refused contract.\n"));
    assert!(text.contains("\n  None. No sponsor rule ends because of a supplied image.\n"));
    // The build record is a part of the descriptor. Another record is another release.
    let other = release::example(21, 23, 5);
    assert!(explain(&chosen, &other, &message).is_err());
    chosen.choices.release_sha256[0] ^= 1;
    assert!(explain(&chosen, &release, &message).is_err());
    chosen.choices.release_sha256[0] ^= 1;
    explain(&chosen, &release, &message).unwrap();
    // The details of another transaction never stand beside the signed digests.
    chosen.transactions.swap(0, 1);
    assert!(explain(&chosen, &release, &message).is_err());
}

/// `seat-sign.py` refuses a longer page too, so nobody can sign it.
#[test]
fn a_page_longer_than_a_person_reads_is_never_written() {
    let (mut review, _) = example();
    let release = release::example(21, 22, 5);
    let checked = checked(&release);
    review.release_sha256 = sha(&release);
    review.transactions = checked.each_ref().map(|one| one.sha256);
    let mut chosen = Chosen {
        known: lists::tests::known(&[]),
        allowed: allowed(&[(21, review.transactions)]),
        target: target(&review),
        choices: review,
        transactions: checked,
        compared: Vec::new(),
        not_run: Vec::new(),
        changes: Vec::new(),
    };
    let page = explain(&chosen, &release, b"request").unwrap();
    // The first line of the page and the lines of the seat signer do not count.
    let own = page.lines().count() - 1 - chosen.choices.lines().len();
    assert!(own < PAGE_LINES / 2, "{own}");
    chosen.compared = vec!["accounts=1".to_owned(); PAGE_LINES - own];
    explain(&chosen, &release, b"request").unwrap();
    chosen.compared.push("accounts=1".to_owned());
    let said = explain(&chosen, &release, b"request").unwrap_err();
    assert!(said.to_string().contains("would have 401 lines"), "{said}");
}

/// Ruling 57. If a stranger could make the page too long, he could stop operation 2. Here he made
/// more rows in the name of a validator than the page shows, in more contracts than it shows, and
/// rows for more pairs of a table and a reason than the converter has.
#[test]
fn no_rows_of_strangers_make_the_page_too_long_to_be_written() {
    let (mut review, _) = example();
    let release = release::example(21, 22, 5);
    let checked = checked(&release);
    review.release_sha256 = sha(&release);
    review.transactions = checked.each_ref().map(|one| one.sha256);
    let validator = lists::tests::address(5);
    let row = |table: &'static str, line: String, kept| lists::Row {
        line,
        table,
        reason: "a synthetic reason",
        owners: vec![validator.clone()],
        sum: None,
        named_by_others: true,
        kept,
    };
    let mut target = target(&review);
    let archived = (0..60).flat_map(|index| {
        let table: &'static str = Box::leak(format!("table_{index}").into_boxed_str());
        let contract = lists::Kept::Contract(format!("contract-{index}"));
        [
            row(table, format!("archived {index}"), None),
            row("contract_rows", format!("kept {index}"), Some(contract)),
        ]
    });
    target.lists[2] = List::new(&archived::ROWS, archived.collect()).unwrap();
    let calls = (0..60).map(|index| row("data_triggers", format!("trigger {index}"), None));
    target.treatment.refused_triggers = List::new(&disposition::TRIGGERS, calls.collect()).unwrap();
    let chosen = Chosen {
        known: lists::tests::known(&[&validator]),
        allowed: allowed(&[(21, review.transactions)]),
        target,
        choices: review,
        transactions: checked,
        compared: Vec::new(),
        not_run: Vec::new(),
        changes: Vec::new(),
    };
    let page = explain(&chosen, &release, b"request").unwrap();
    let own = page.lines().count() - 1 - chosen.choices.lines().len();
    // The rest is for the lines of both States, of the offline money and of the tests.
    assert!(own <= PAGE_LINES - 80, "{own}");
    assert!(page.contains("\n    table=table_59 rows=1 owners=1 reason="));
    assert!(page.contains("\n    and 40 more contracts. Read them in the file.\n"));
    assert_eq!(page.matches("\n    and 100 more of these rows.").count(), 1);
    assert_eq!(page.matches("\n    and 40 more of these rows.").count(), 1);
}

/// Finding 45. A splitter for records with fixed fields takes at most 1,024 members. The tables of
/// programs and addresses can have more rows.
#[test]
fn every_row_of_a_table_is_read_and_a_damaged_table_is_refused() {
    let long: Vec<_> = (0..1_100).map(|n| format!(r#""{n}":[{n}]"#)).collect();
    let long = format!("{{{}}}", long.join(","));
    assert!(parts(&long).is_err());
    let rows = every_row(&long).unwrap();
    assert_eq!((rows.len(), &*rows["1099"]), (1_100, "[1099]"));
    assert!(every_row("{}").unwrap().is_empty());
    for (table, reason) in [
        (r#"{"a":1,"a":1}"#, "two rows a"),
        (r#"{"\u0061":1}"#, "escaped"),
        (r#"{"a":1} 2"#, "damaged"),
        (r#"{"a":1"#, "damaged"),
        ("[1]", "damaged"),
    ] {
        let refusal = every_row(table).unwrap_err().to_string();
        assert!(refusal.contains(reason), "{table}: {refusal}");
    }
}

/// Finding 45. The codec takes no longer frame than 64 MiB, and that limit counts for the whole
/// process. Rows of strangers can make a record of this seat longer.
#[test]
fn a_record_longer_than_the_limit_of_the_codec_is_read_and_checked() {
    let limit = norito::core::max_archive_len();
    let long = "x".repeat(usize::try_from(limit).unwrap() + 1);
    let bytes = norito::encode_canonical(&long).unwrap();
    assert!(norito::decode_canonical::<String>(&bytes).is_err());
    assert!(own_record::<String>(&bytes).unwrap() == long);
    assert_eq!(norito::core::max_archive_len(), limit);

    // Every byte of the header counts, and nothing may follow.
    let bytes = norito::encode_canonical(&"short".to_owned()).unwrap();
    assert_eq!(own_record::<String>(&bytes).unwrap(), "short");
    for at in 0..norito::core::Header::SIZE {
        let mut changed = bytes.clone();
        changed[at] ^= 1;
        assert!(own_record::<String>(&changed).is_err(), "{at}");
    }
    assert!(own_record::<String>(&[bytes.as_slice(), &[0]].concat()).is_err());
    assert!(own_record::<String>(&bytes[..bytes.len() - 1]).is_err());
    assert!(own_record::<String>(&[]).is_err());
    // The same bytes with the name of another type.
    let other = norito::encode_canonical(&b"short".to_vec()).unwrap();
    assert!(own_record::<String>(&other).is_err());
}

/// A second signature for the same A needs a reason that a person can read.
#[test]
fn a_page_of_new_choices_says_what_they_change() {
    let (mut review, _) = example();
    let release = release::example(21, 22, 5);
    let checked = checked(&release);
    review.release_sha256 = sha(&release);
    review.transactions = checked.each_ref().map(|one| one.sha256);
    review.replaces = [77; 32];
    let own = review.transactions;
    let mut chosen = Chosen {
        known: lists::tests::known(&[]),
        target: target(&review),
        choices: review,
        transactions: checked,
        compared: Vec::new(),
        not_run: Vec::new(),
        allowed: allowed(&[(23, own), (22, own), (21, own)]),
        changes: vec![Difference::Node, Difference::Evidence],
    };
    let tests = "Operations 1 and 3 name the programs of the first choices.";
    let pair = "Every transaction that no block used stays valid until its lifetime ends.";
    let finished = "AN OLD BLOCK MAY STILL BE FINISHED.";
    let page = explain(&chosen, &release, b"request").unwrap();
    let place = |part: &str| page.find(part).unwrap_or_else(|| panic!("{part}: {page}"));
    assert!(place("The complete list is the file") < place("THESE CHOICES REPLACE EARLIER ONES"));
    assert!(place("confirmed this to each other.\n\n") < place("Operation 2: "));
    for part in [
        "number 3 of the chain",
        "only these differ:\n    the node\n    the evidence about the tests\n  The converted",
        tests,
        "No earlier choices name another transaction.",
    ] {
        place(part);
    }
    assert!(!page.contains(pair) && !page.contains(finished));
    // Only the transactions are new. The page names every old one that a certified block may
    // still carry, for each block and with the choices that brought it.
    chosen.changes = vec![Difference::SecondTransaction];
    let first = [[31; 32], [32; 32]];
    chosen.allowed = allowed(&[(21, first), (21, [own[0], [33; 32]]), (21, own)]);
    let page = explain(&chosen, &release, b"request").unwrap();
    assert!(page.contains("only these differ:\n    the transaction in A+2\n  The converted"));
    assert!(page.contains(pair) && page.contains(finished) && !page.contains(tests));
    let [a, b, c] = [31, 32, 33].map(|digest| hex::encode([digest; 32]));
    assert!(
        page.contains(&format!(
            "named it first:\n    A+1 {a} number 1\n    A+2 {b} number 1\n    A+2 {c} number 2\n  A new"
        )),
        "{page}"
    );
}

/// This seat finds the first link itself. Without that, corrected programs could never pass the
/// checks of operations 1 and 3, which name the first ones.
#[test]
fn operations_1_and_3_are_checked_with_the_programs_of_the_first_choices() {
    let (_tmp, local) = private();
    let (first, second) = (release::example(21, 22, 5), release::example(23, 24, 5));
    let stated = [&first, &second].map(|release| evidence::example(release));
    let (review, keys) = example();
    assert_eq!(review.release_sha256, sha(&first));
    let old = signed(&review, &keys);
    // Before the first choices the seat's own programs are the first ones.
    assert!(Chain::open(&local, &first).is_err());
    write(&local, EVIDENCE_FILE, &stated[0]);
    let chain = Chain::open(&local, &first).unwrap();
    assert_eq!(chain.first().descriptor, first);
    assert_eq!(chain.first().evidence, stated[0]);
    assert!(
        chain
            .earlier
            .admit(&review, chain.own())
            .unwrap()
            .is_empty()
    );
    let donor = &review.source;
    authorization::before_any_choices(&local, donor).unwrap();
    // The evidence names exact programs, so it does not fit the corrected ones.
    assert!(Chain::open(&local, &second).is_err());

    put_link(&local, &old, &first, &stated[0]);
    write(&local, EVIDENCE_FILE, &stated[1]);
    let chain = Chain::open(&local, &second).unwrap();
    assert_eq!(chain.own().descriptor, second);
    assert_eq!(chain.first().descriptor, first);
    assert_eq!(chain.first().evidence, stated[0]);
    // Nobody asks the validators or an author again.
    let said = authorization::before_any_choices(&local, donor).unwrap_err();
    assert!(said.to_string().contains("never change"), "{said}");

    // The new choices, as `compose` makes them, are the next link and change only programs.
    let transactions = checked(&first);
    let new = compose(
        review.source.clone(),
        review.carried,
        &chain,
        review.lanes.clone(),
        &target(&review),
        &transactions,
    )
    .unwrap();
    assert_eq!(new.release_sha256, sha(&second));
    assert_eq!(new.evidence, sha(&stated[1]));
    assert_eq!(new.replaces, old.sha256());
    let changes = chain.earlier.admit(&new, chain.own()).unwrap();
    assert!(changes.contains(&Difference::Node) && changes.contains(&Difference::Evidence));
    // The replaced ones, put back beside their link, are not the present ones.
    write(&local, EVIDENCE_FILE, &stated[0]);
    let back = Chain::open(&local, &first).unwrap();
    let said = back.earlier.admit(&review, back.own()).unwrap_err();
    assert!(said.to_string().contains("were replaced"), "{said}");
}

/// Ruling 58. A file of operation 1 from before the correction is refused, and the text names the
/// complete order. A receipt inside the converted State gets the same text.
#[test]
fn an_old_operation_1_is_refused_with_the_order_of_the_commands() {
    let (_tmp, local) = private();
    let accepted = |_: &[u8]| Ok(());
    let said = receipt(&local, accepted).unwrap_err().to_string();
    assert!(said.contains("operation 1 comes first"), "{said}");
    write(&local, RECEIPT, b"operation 1");
    assert_eq!(receipt(&local, accepted).unwrap(), b"operation 1");
    let refused = |_: &[u8]| Err("another request".to_owned());
    let said = receipt(&local, refused).unwrap_err().to_string();
    let order = [
        "another request",
        "operation 1 again",
        "operation 3 again",
        "both new files into LOCAL",
        "convert-state again",
        "then operation 2",
    ];
    let places = order.map(|part| said.find(part).unwrap_or_else(|| panic!("{part}: {said}")));
    assert!(places.is_sorted(), "{said}");
}

/// Ruling 58. Corrected programs may need another operation 1 for the same A. That is allowed
/// until signed choices exist here, whether they are the present ones or replaced ones.
#[test]
fn operation_1_can_be_made_again_until_the_first_choices_exist() {
    let (_tmp, local) = private();
    let (review, keys) = example();
    let donor = &review.source;
    let before = |donor: &Cut| authorization::before_any_choices(&local, donor);
    // An old certificate or old dispositions in the folder do not count.
    write(&local, RECEIPT, b"the operation 1 before");
    write(&local, consent::RECORD, b"the operation 3 before");
    before(donor).unwrap();
    before(donor).unwrap();

    let old = signed(&review, &keys);
    write(&local, CHOICES_FILE, &old.to_bytes().unwrap());
    let said = before(donor).unwrap_err().to_string();
    assert!(said.contains("signed already"), "{said}");
    // The folder still belongs to an older last old block. The text says what to do.
    let mut next = donor.clone();
    next.height += 1;
    let another = |donor: &Cut| {
        let said = before(donor).unwrap_err().to_string();
        assert!(said.contains("another last old block"), "{said}");
        assert!(said.contains("height 6001 hash 0101"), "{said}");
        assert!(
            said.ends_with("A new last old block gets a new LOCAL"),
            "{said}"
        );
    };
    another(&next);
    let mut other = donor.clone();
    other.block[0] ^= 2;
    another(&other);
    // The same if only the folder of the replaced choices is left over.
    std::fs::remove_file(local.join(CHOICES_FILE)).unwrap();
    before(donor).unwrap();
    let release = release::example(21, 22, 5);
    put_link(&local, &old, &release, &evidence::example(&release));
    another(&next);
    assert!(
        before(donor)
            .unwrap_err()
            .to_string()
            .contains("signed already")
    );
    // A file that cannot be read is no reason to go on.
    write(&local, CHOICES_FILE, b"no choices");
    let said = before(donor).unwrap_err().to_string();
    assert!(said.contains(CHOICES_FILE), "{said}");
}

/// The folder of one replaced link, as the operator puts it there.
pub(super) fn put_link(local: &Path, old: &SignedChoices, release: &[u8], stated: &[u8]) {
    PrivateDirectory::open_or_create(local.join(FOLDER)).unwrap();
    let name = hex::encode(old.sha256());
    let link: [(&str, &[u8]); 3] = [
        (CHOICES_FILE, &old.to_bytes().unwrap()),
        ("release.norito", release),
        (EVIDENCE_FILE, stated),
    ];
    publish(&local.join(FOLDER).join(name), &link).unwrap();
}

/// What a chain of choices allows. Each link has a release from this seed and these two
/// transactions, and the last one is the present one. Every earlier link is signed.
fn allowed(links: &[(u8, [[u8; 32]; 2])]) -> AllowedTransactions {
    let (mut review, keys) = example();
    let (last, old) = links.split_last().unwrap();
    let mut chain = Vec::new();
    let files = |seed: u8| {
        let release = release::example(seed, 22, 5);
        let stated = evidence::example(&release);
        (release, stated)
    };
    let name = |review: &mut Review, (seed, pair): &(u8, [[u8; 32]; 2])| {
        let (release, stated) = files(*seed);
        review.release_sha256 = sha(&release);
        review.evidence = sha(&stated);
        review.transactions = *pair;
        (release, stated)
    };
    for link in old {
        let (release, stated) = name(&mut review, link);
        let programs = Programs {
            descriptor: &release,
            evidence: &stated,
        };
        let signed = signed(&review, &keys);
        chain.push(Link::open(&signed.to_bytes().unwrap(), programs).unwrap());
        review.replaces = signed.sha256();
    }
    let (release, stated) = name(&mut review, last);
    let programs = Programs {
        descriptor: &release,
        evidence: &stated,
    };
    AllowedTransactions::of(&review, programs, &Earlier::join(chain).unwrap()).unwrap()
}

fn network() -> NetworkId {
    NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::prehashed(
        TAIRA_NETWORK_ID_V1,
    )))
}

/// One log entry, signed with a key from a fixed seed.
fn transaction(text: String, created_ms: u64) -> SignedTransaction {
    lasting(text, created_ms, 5_000)
}

/// The same with this lifetime.
pub(super) fn lasting(text: String, created_ms: u64, life_ms: u64) -> SignedTransaction {
    let key = KeyPair::from_seed(vec![7; 32], Algorithm::Ed25519);
    let mut builder = TransactionBuilder::new(
        network(),
        AccountId::new(key.public_key().clone()),
        FeePaymentIntent::authority(Vec::new(), None),
    );
    builder.set_creation_time(Duration::from_millis(created_ms));
    builder.set_ttl(Duration::from_millis(life_ms));
    builder
        .with_instructions([Log::new(Level::INFO, text)])
        .sign(key.private_key())
}

/// The two chosen transactions for this release.
fn pair(release: &[u8]) -> [SignedTransaction; 2] {
    let commit = release::source(release).unwrap().commit;
    [Position::First, Position::Second]
        .map(|position| transaction(transactions::text(position, &commit), 1_000))
}

fn checked(release: &[u8]) -> [Checked; 2] {
    let (_tmp, local) = private();
    for (name, signed) in TRANSACTION_FILES.iter().zip(pair(release)) {
        write(&local, name, &signed.encode_wire_v1().unwrap());
    }
    read_transactions(&local, release, &Earlier::default()).unwrap()
}

/// What the check of the converted State would report for these choices.
///
/// The rows are those of [`example`].
fn target(review: &Review) -> Target {
    let [refused_triggers, stopped_sponsorships] = example_rows();
    let empty = |part| List::new(part, Vec::new()).unwrap();
    Target {
        receipt: review.runtime_certificate_sha256,
        dispositions: review.dispositions_sha256,
        treatment: disposition::Treatment {
            counts: String::new(),
            refused_triggers,
            stopped_sponsorships,
            supplied: BTreeSet::new(),
        },
        reservations: review.reservations,
        money: GivenUp {
            rows: review.accepted_offline_remainders.clone(),
            lines: Vec::new(),
        },
        lists: [
            empty(&returned_stakes::STAKES),
            empty(&archived::PROPOSALS),
            empty(&archived::ROWS),
        ],
    }
}

/// A block that carries these transactions. Its seal is synthetic, because `check_made` gets
/// its block only from the check of the certificate.
fn block(height: u64, carried: Vec<SignedTransaction>) -> SignedBlock {
    let header = BlockHeader::new(NonZeroU64::new(height).unwrap(), None, None, 1_000, 0);
    let key = KeyPair::from_seed(vec![8; 32], Algorithm::BlsNormal);
    let seal = BlockSignature::new(0, SignatureOf::from_hash(key.private_key(), header.hash()));
    SignedBlock::presigned(seal, header, carried)
}

/// A merge whose transactions were all left out adds no entry to the block. The entries of
/// this block are therefore exactly the chosen ones, and still it is another block.
#[test]
fn a_new_block_that_merges_a_lane_is_refused() {
    let release = release::example(21, 22, 5);
    let [first, _] = pair(&release);
    let chosen = checked(&release).map(|one| one.sha256);
    let made = |lane_merge: Option<SumeragiLaneMergeSection>| {
        let block = SignedBlock::unsigned_with_payload(BlockPayload {
            header: BlockHeader::new(NonZeroU64::new(6002).unwrap(), None, None, 1_000, 0),
            external_entrypoints: vec![first.clone().into()],
            da_commitments: None,
            da_proof_policies: None,
            da_pin_intents: None,
            npos_consensus_effects: None,
            global_beacon_pulse: None,
            execution_context: Some(BlockExecutionContextBundle {
                version: 1,
                external: Vec::new(),
                lane_merge,
            }),
        });
        let reported = RunBlock {
            height: 6002,
            block: Hash::from(block.header().hash()).into(),
            result: [42; 32],
        };
        super::super::check_made(&block, [42; 32], reported, &allowed(&[(21, chosen)]))
            .map_err(|error| error.to_string())
    };
    made(None).unwrap();
    let refused = made(Some(SumeragiLaneMergeSection::default())).unwrap_err();
    assert!(refused.contains("merges a lane"), "{refused}");
}

/// The votes of A+1 and A+2 accept any valid transaction. This check does not.
#[test]
fn a_new_block_with_another_valid_transaction_is_refused() {
    let release = release::example(21, 22, 5);
    let [first, second] = pair(&release);
    let chosen = checked(&release).map(|one| one.sha256);
    let commit = release::source(&release).unwrap().commit;
    // The same text and the same signer. Only the time of creation differs.
    let later = transaction(transactions::text(Position::First, &commit), 1_001);
    let allowed = allowed(&[(21, chosen)]);
    let made = |height: u64, carried: Vec<SignedTransaction>| {
        let block = block(height, carried);
        let reported = RunBlock {
            height,
            block: Hash::from(block.header().hash()).into(),
            result: [42; 32],
        };
        super::super::check_made(&block, [42; 32], reported, &allowed)
            .map_err(|error| error.to_string())
    };
    made(6002, vec![first.clone()]).unwrap();
    made(6003, vec![second.clone()]).unwrap();
    for (height, carried, reason) in [
        (6002, vec![later], "another transaction"),
        (6002, vec![second.clone()], "another transaction"),
        (6003, vec![first.clone()], "another transaction"),
        (6002, Vec::new(), "exactly one"),
        (6002, vec![first.clone(), second], "exactly one"),
        (6002, vec![first.clone(), first.clone()], "exactly one"),
    ] {
        let refused = made(height, carried).unwrap_err();
        assert!(refused.contains(reason), "{refused}");
    }
    // The right transaction in a block that is not the reported one.
    let block = block(6002, vec![first]);
    let own = RunBlock {
        height: 6002,
        block: Hash::from(block.header().hash()).into(),
        result: [42; 32],
    };
    let check = |reported: RunBlock, result: [u8; 32]| {
        super::super::check_made(&block, result, reported, &allowed)
    };
    check(own, [42; 32]).unwrap();
    assert!(check(own, [43; 32]).is_err());
    let others = [
        RunBlock {
            height: 6003,
            ..own
        },
        RunBlock {
            block: [41; 32],
            ..own
        },
    ];
    for other in others {
        let refused = check(other, [42; 32]).unwrap_err().to_string();
        assert!(refused.contains("facts of the run"), "{refused}");
    }
}

/// Ruling 55. Both final blocks are compared by this one function: in `certified`, for the
/// request and the files of operation 4, and in `Handoff::run`, for its certificate.
#[test]
fn a_final_block_with_the_transaction_of_replaced_choices_is_right() {
    let release = release::example(21, 22, 5);
    let commit = release::source(&release).unwrap().commit;
    let made = |created_ms: u64| {
        [Position::First, Position::Second]
            .map(|position| transaction(transactions::text(position, &commit), created_ms))
    };
    let digests = |pair: &[SignedTransaction; 2]| {
        pair.each_ref()
            .map(|one| sha(&one.encode_wire_v1().unwrap()))
    };
    let (old, new, unknown) = (made(1_000), made(1_001), made(1_002));
    let allowed = allowed(&[(21, digests(&old)), (21, digests(&new))]);
    let check = |height: u64, carried: &SignedTransaction| {
        let block = block(height, vec![carried.clone()]);
        let reported = RunBlock {
            height,
            block: Hash::from(block.header().hash()).into(),
            result: [42; 32],
        };
        super::super::check_made(&block, [42; 32], reported, &allowed)
            .map_err(|error| error.to_string())
    };
    for (place, height) in [(0, 6002), (1, 6003)] {
        for (pair, replaced) in [(&new, None), (&old, Some(1))] {
            let named = check(height, &pair[place]).unwrap();
            assert_eq!(named.sha256, digests(pair)[place]);
            assert_eq!(named.replaced, replaced);
        }
        for wrong in [&new[1 - place], &old[1 - place], &unknown[place]] {
            let refused = check(height, wrong).unwrap_err();
            assert!(refused.contains("another transaction"), "{refused}");
        }
    }
    let refused = check(6004, &new[0]).unwrap_err();
    assert!(refused.contains("neither A+1 nor A+2"), "{refused}");
}

/// `choose` puts the rows that were checked against the State into the choices, and no others.
#[test]
fn the_choices_hold_the_checked_rows_of_offline_money_and_nothing_else() {
    use offline_money::fixture;
    let (review, _) = example();
    let release = release::example(21, 22, 5);
    let transactions = checked(&release);
    let (_seat, seat) = private();
    let stated = evidence::example(&release);
    write(&seat, EVIDENCE_FILE, &stated);
    let chain = Chain::open(&seat, &release).unwrap();
    let compose = |accepted: Vec<OfflineRemainder>| {
        let mut target = target(&review);
        target.money.rows = accepted;
        compose(
            review.source.clone(),
            review.carried,
            &chain,
            review.lanes.clone(),
            &target,
            &transactions,
        )
        .unwrap()
    };
    // The list on file passed the check against the open money of this State.
    let (_tmp, local) = private();
    write(
        &local,
        offline_money::RECORD,
        fixture::file(&fixture::exact()).as_bytes(),
    );
    let list = offline_money::on_file(&PrivateDirectory::open(&local).unwrap()).unwrap();
    let snapshot = fixture::open_world().0.snapshot();
    offline_money::check_snapshot(&snapshot, Accepted::Unsigned(&list)).unwrap();
    let choices = compose(list.rows().to_vec());
    let expected = fixture::exact();
    assert_eq!(choices.accepted_offline_remainders, expected);
    // Every other value is the one that was checked, too.
    let mut same = review.clone();
    same.accepted_offline_remainders = expected;
    same.release_sha256 = sha(&release);
    same.transactions = transactions.each_ref().map(|one| one.sha256);
    assert_eq!(choices, same);
    assert!(compose(Vec::new()).accepted_offline_remainders.is_empty());
}

/// [`verify_target`] puts this value into its result as it is. A list that was checked and then
/// lost would show only after the four have signed the choices.
#[test]
fn the_checked_rows_of_offline_money_are_handed_on() {
    use offline_money::fixture;
    let snapshot = fixture::open_world().0.snapshot();
    let (_tmp, local) = private();
    let refused = given_up(&local, &snapshot).err().unwrap().to_string();
    assert!(refused.contains("1711"), "{refused}");
    let expected = fixture::exact();
    write(
        &local,
        offline_money::RECORD,
        fixture::file(&expected).as_bytes(),
    );
    let money = given_up(&local, &snapshot).unwrap();
    assert_eq!(money.rows, expected);
    assert_eq!(money.rows.len(), 2);
    // The page for the signers names exactly these rows.
    let digest = offline_money::accepted_digest(&expected).unwrap();
    let shown = |line: &&String| line.contains(&hex::encode(digest));
    assert_eq!(money.lines.iter().filter(shown).count(), 1);
}

/// Four equal digests do not make a State. The file must open, and only at A+1.
#[test]
fn a_new_state_that_does_not_open_at_a_plus_1_is_refused() {
    let ran = Ran::new();
    let addresses = OriginalAddresses::enter();
    let refused = |raw: &[u8], facts: &RunFacts| {
        let refused = new_state(raw, facts, &addresses).unwrap_err();
        refused.to_string()
    };
    let raw = b"synthetic State at A+1".as_slice();
    // The digest fits. The base compared nothing but this digest here.
    ran.evidence().unwrap();
    let text = refused(raw, &ran.facts);
    assert!(text.contains("cold restore refused at 6002"), "{text}");
    let mut other = ran.facts;
    other.target_snapshot[0] ^= 1;
    let text = refused(raw, &other);
    assert!(text.contains("changed during review"), "{text}");
    // A complete JSON object without the parts of a State is no State either.
    let raw = br#"{"world":{},"sccp":{}}"#.as_slice();
    let mut other = ran.facts;
    other.target_snapshot = sha(raw);
    let text = refused(raw, &other);
    assert!(text.contains("cold restore refused at 6002"), "{text}");
    // What the opened State holds must be what the four chose.
    let review = &ran.review;
    let (contracts, names) = (review.dispositions_sha256, review.reservations);
    same_as_chosen(review, contracts, names).unwrap();
    assert!(same_as_chosen(review, [1; 32], names).is_err());
    let mut fewer = names;
    fewer.count -= 1;
    assert!(same_as_chosen(review, contracts, fewer).is_err());
    let mut others = names;
    others.sha256[0] ^= 1;
    assert!(same_as_chosen(review, contracts, others).is_err());
}

#[test]
fn the_page_for_operation_4_begins_with_the_lines_of_the_signer() {
    let statement = ["Last old block (A)  height 6001", "second line"].map(str::to_owned);
    let [first, second] = [[31; 32], [32; 32]];
    let allowed = allowed(&[(21, [first, [33; 32]]), (21, [[34; 32], second])]);
    // The run finished an old A+1, and then made the A+2 of the present choices.
    let carried = [allowed.at(6002)[1], allowed.at(6003)[0]];
    let text = explain_facts(&statement, [77; 32], &carried);
    assert!(text.starts_with(&format!(
        "taira-page:v1 purpose=migration network={} request={}\nLast old block (A)  height 6001\n\
         second line\n\nOperation 4: ",
        hex::encode(TAIRA_NETWORK_ID_V1),
        hex::encode([77; 32])
    )));
    for line in [
        "Checked: A+1 and A+2 each carry one transaction that the four chose, and no lane merge.",
        "  A+1 carries the transaction",
        &format!("    {}", hex::encode(first)),
        "    Number 1 of the chain of choices named it. Later choices replaced them, but",
        "  A+2 carries the transaction",
        &format!("    {}", hex::encode(second)),
        "    The present choices name it.",
        "NOT checked here: the root of the snapshot, and the balances in it.",
        "Checked: the snapshot opens at A+1 and holds the approved runtime, contracts and names.",
        &format!("Its SHA-256 is {}.", hex::encode([77; 32])),
    ] {
        assert_eq!(text.lines().filter(|found| *found == line).count(), 1);
    }
}

#[test]
fn detached_approval_directory_and_publication_are_exclusive() {
    let tmp = tempfile::tempdir().unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(tmp.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let path = tmp.path().canonicalize().unwrap().join("approvals");
    let (review, keys) = example();
    let frame = norito::encode_canonical_with_prefix(&review, APPROVAL).unwrap();
    let signatures = keys
        .each_ref()
        .map(|k| Signature::new(k.private_key(), &frame));
    let files = signatures
        .iter()
        .zip(["0.sig", "1.sig", "2.sig", "3.sig"])
        .map(|(s, name)| (name, s.payload()))
        .collect::<Vec<_>>();
    publish(&path, &files).unwrap();
    assert!(publish(&path, &files).is_err());
    verify(&review, &detached(&path).unwrap()).unwrap();
    std::fs::write(path.join("unreviewed"), b"x").unwrap();
    assert!(detached(&path).is_err());
    assert!(!accepts("commission-request", 6));
    assert!(!accepts("commission-approve", 5));
    assert!(accepts("commission-source", 1));
}

#[test]
fn authorization_actions_have_no_inline_signers_or_optional_source() {
    for (action, count) in [
        ("commission-consent-request", 6),
        ("commission-consent-assemble", 7),
        ("commission-consent-review", 4),
        ("commission-dispositions", 3),
        ("commission-runtime-request", 3),
        ("commission-runtime-assemble", 4),
        ("commission-request", 3),
        ("commission-approve", 4),
        ("commission-facts", 3),
    ] {
        for len in 0..=8 {
            assert_eq!(accepts(action, len), len == count);
        }
    }
    assert!(!accepts("commission-runtime-sign", 4));
    // No command takes a new block, an accepted amount or a signature as a value.
    assert!(!accepts("commission-facts-sign", 3));
    // No command asks an author to sign for a converted image.
    assert!(!accepts("commission-author-request", 2));
    assert!(!accepts("commission-author-verify", 3));
    assert!(!accepts("commission-author-sign", 3));
    assert!(!accepts("commission-consent-sign", 7));
}

#[test]
fn a_foreign_cut_cannot_obtain_a_runtime_request_even_with_four_validators() {
    let (review, _) = example();
    let donor = &review.source;
    let addresses = OriginalAddresses::enter();
    let nothing = Programs {
        descriptor: &[],
        evidence: &[],
    };
    let error = authorization::runtime(donor, "{}", &donor.committee, nothing, &addresses)
        .err()
        .expect("wrong boundary");
    assert!(error.to_string().contains("electorate"));
}

#[test]
fn the_reviewed_cut_is_selected_only_by_its_own_digest() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join(SOURCE_REVIEW);
    let store = |cut: &Cut| {
        let bytes = norito::encode_canonical(cut).unwrap();
        std::fs::write(&path, &bytes).unwrap();
        <[u8; 32]>::from(Sha256::digest(&bytes))
    };
    // Any height after the foundation is admissible. None is built in.
    for height in [FOUNDATION_HEIGHT + 1, 22_483, 30_000] {
        let mut source = example().0.source;
        source.height = height;
        let pin = store(&source);
        let (cut, bytes) = pinned_review(tmp.path(), pin).unwrap();
        assert_eq!(cut.height, height);
        assert_eq!(<[u8; 32]>::from(Sha256::digest(&bytes)), pin);
        assert!(pinned_review(tmp.path(), [1; 32]).is_err());
        assert!(pinned_review(tmp.path(), source.snapshot_sha256).is_err());
    }
    let refuse = |change: fn(&mut Cut)| {
        let mut source = example().0.source;
        change(&mut source);
        let pin = store(&source);
        assert!(pinned_review(tmp.path(), pin).is_err());
    };
    refuse(|cut| cut.network[0] ^= 1);
    refuse(|cut| cut.foundation_height += 1);
    refuse(|cut| cut.foundation_block[0] ^= 1);
    refuse(|cut| cut.height = FOUNDATION_HEIGHT);
    refuse(|cut| cut.committee[1] = cut.committee[0].clone());

    let mut bytes = norito::encode_canonical(&example().0.source).unwrap();
    bytes.push(0);
    std::fs::write(&path, &bytes).unwrap();
    assert!(pinned_review(tmp.path(), Sha256::digest(&bytes).into()).is_err());
}

#[test]
fn the_runtime_authorization_names_the_authenticated_cut() {
    let donor = example().0.source;
    let cut = authorization::source_cut(&donor);
    assert_eq!(cut.height, donor.height);
    assert_eq!(cut.block, donor.block);
    assert_eq!(cut.snapshot_sha256, donor.snapshot_sha256);
}

/// A private folder like the ones that the operator uses.
pub(super) fn private() -> (tempfile::TempDir, std::path::PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(tmp.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let path = tmp.path().canonicalize().unwrap();
    (tmp, path)
}

/// A private folder gives only files that nobody else can read.
pub(super) fn write(folder: &Path, name: &str, bytes: &[u8]) {
    let path = folder.join(name);
    let _ = std::fs::remove_file(&path);
    std::fs::write(&path, bytes).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
}

pub(super) fn signed(review: &Review, keys: &[KeyPair; 4]) -> SignedChoices {
    let message = review.signing_bytes().unwrap();
    let signatures = keys
        .each_ref()
        .map(|key| Signature::new(key.private_key(), &message));
    SignedChoices::assemble(review.clone(), signatures).unwrap()
}

/// A private folder after a run: signed choices, facts, and the State at A+1.
struct Ran {
    _tmp: tempfile::TempDir,
    local: std::path::PathBuf,
    review: Review,
    facts: RunFacts,
}

impl Ran {
    fn new() -> Self {
        Self::over(&offline_money::fixture::settled_world().snapshot())
    }

    /// The choices accept no open money.
    fn over(snapshot: &[u8]) -> Self {
        let (tmp, local) = private();
        let (mut review, keys) = example();
        review.source.snapshot_sha256 = sha(snapshot);
        review.carried.source_snapshot = sha(snapshot);
        write(&local, "source.snapshot", snapshot);
        let signed = signed(&review, &keys);
        let facts = RunFacts {
            choices_sha256: signed.sha256(),
            first: RunBlock {
                height: 6002,
                block: [41; 32],
                result: [42; 32],
            },
            second: RunBlock {
                height: 6003,
                block: [43; 32],
                result: [44; 32],
            },
            target_snapshot: sha(b"synthetic State at A+1"),
            published_target: [46; 32],
            target_context: sha(b"synthetic record of A+1"),
        };
        write(&local, CHOICES_FILE, &signed.to_bytes().unwrap());
        write(&local, FACTS_FILE, &facts.to_bytes().unwrap());
        write(&local, "target.snapshot", b"synthetic State at A+1");
        write(&local, "target.world", &[46; 32]);
        write(&local, "target.context", b"synthetic record of A+1");
        let release = release::example(21, 22, 5);
        write(&local, EVIDENCE_FILE, &evidence::example(&release));
        write(&local, "release.norito", &release);
        Self {
            _tmp: tmp,
            local,
            review,
            facts,
        }
    }

    fn own(&self) -> Result<Local> {
        let review = &self.review;
        super::super::signed_evidence(
            &self.local,
            &review.source,
            &review.carried,
            review.release_sha256,
        )
    }

    fn evidence(
        &self,
    ) -> Result<(
        RunFacts,
        iroha_data_model::sumeragi_finality::taira_history::migration::TairaMigrationEvidenceV1,
    )> {
        self.own().map(|local| (local.facts, local.evidence))
    }

    fn refused(&self, reason: &str) {
        let error = self.evidence().unwrap_err().to_string();
        assert!(error.contains(reason), "{error}");
    }
}

#[test]
fn operation_4_is_refused_without_operation_2_and_without_the_facts() {
    let ran = Ran::new();
    let (facts, evidence) = ran.evidence().unwrap();
    assert_eq!(facts, ran.facts);
    assert_eq!(evidence.published_target, [46; 32]);

    // The trial makes no certified block, so it writes no facts. Then there is nothing to sign.
    std::fs::remove_file(ran.local.join(FACTS_FILE)).unwrap();
    ran.refused("the run has written no facts");
    write(&ran.local, FACTS_FILE, &ran.facts.to_bytes().unwrap());
    let approval = std::fs::read(ran.local.join(CHOICES_FILE)).unwrap();
    std::fs::remove_file(ran.local.join(CHOICES_FILE)).unwrap();
    ran.refused("operation 2 comes first");
    // Choices without signatures are no operation 2.
    let bare = norito::encode_canonical(&ran.review).unwrap();
    write(&ran.local, CHOICES_FILE, &bare);
    assert!(ran.evidence().is_err());
    write(&ran.local, CHOICES_FILE, &approval);
    ran.evidence().unwrap();
}

/// Operation 4 reads the whole chain from the folder of the seat. It takes the old transactions
/// from the signed links only, and it never leaves a missing link out.
#[test]
fn operation_4_knows_the_transactions_of_every_link() {
    let mut ran = Ran::new();
    let digests = |local: &Local, height: u64| -> Vec<[u8; 32]> {
        let allowed = local.allowed.at(height);
        allowed.iter().map(|one| one.sha256).collect()
    };
    let own = ran.own().unwrap();
    assert_eq!(digests(&own, 6002), [[22; 32]]);
    assert_eq!(digests(&own, 6003), [[23; 32]]);

    let old = signed(&ran.review, &example().1);
    ran.review.replaces = old.sha256();
    ran.review.transactions = [[24; 32], [25; 32]];
    let new = signed(&ran.review, &example().1);
    ran.facts.choices_sha256 = new.sha256();
    write(&ran.local, CHOICES_FILE, &new.to_bytes().unwrap());
    write(&ran.local, FACTS_FILE, &ran.facts.to_bytes().unwrap());
    ran.refused("those files are missing");
    let release = release::example(21, 22, 5);
    put_link(&ran.local, &old, &release, &evidence::example(&release));
    let own = ran.own().unwrap();
    assert_eq!(digests(&own, 6002), [[24; 32], [22; 32]]);
    assert_eq!(digests(&own, 6003), [[25; 32], [23; 32]]);
    // The statements about the tests belong to the programs of these choices.
    std::fs::remove_file(ran.local.join(EVIDENCE_FILE)).unwrap();
    ran.refused(EVIDENCE_FILE);
}

/// Four valid signatures over an empty list do not make open money disappear.
#[test]
fn operation_4_is_refused_while_money_is_open_that_nobody_signed() {
    let ran = Ran::over(&offline_money::fixture::open_world().0.snapshot());
    ran.refused("open_units=5212 accepted_units=0");
    // The file of one seat does not help. It is not read here.
    let rows = offline_money::fixture::file(&offline_money::fixture::exact());
    write(&ran.local, offline_money::RECORD, rows.as_bytes());
    ran.refused("open_units=5212 accepted_units=0");
}

/// T8 on the seat of the importer. The seat with the other A+2 gets another statement, and its
/// own signature can never complete the certificate of the first one.
#[test]
fn facts_of_another_run_are_refused() {
    let ran = Ran::new();
    let (own, ours) = ran.evidence().unwrap();
    let put = |facts: RunFacts| write(&ran.local, FACTS_FILE, &facts.to_bytes().unwrap());

    let mut other = own;
    other.second.block = [47; 32];
    put(other);
    let (_, theirs) = ran.evidence().unwrap();
    assert_ne!(ours, theirs);
    assert!(
        ours.check_successor(theirs.successor_block, theirs.successor_result)
            .is_err()
    );
    // The operator's pins name the two blocks in this seat's own store.
    let pins = [own.first, own.second].map(|made| (made.block, made.result));
    super::super::check_pins(&own, pins).unwrap();
    assert!(super::super::check_pins(&other, pins).is_err());

    let mut other = own;
    other.choices_sha256[0] ^= 1;
    put(other);
    ran.refused("other choices");
    let mut other = own;
    other.target_snapshot[0] ^= 1;
    put(other);
    ran.refused("another snapshot or State");
    let mut other = own;
    other.published_target[0] ^= 1;
    put(other);
    ran.refused("another snapshot or State");
    put(own);
    write(&ran.local, "target.snapshot", b"another State at A+1");
    ran.refused("another snapshot or State");
    write(&ran.local, "target.snapshot", b"synthetic State at A+1");
    ran.evidence().unwrap();
    // Another record of A+1 that would fit the same certified result.
    write(&ran.local, "target.context", b"another record of A+1");
    ran.refused("another context record");
}

#[test]
fn signed_choices_about_another_cut_conversion_or_release_are_refused() {
    let mut ran = Ran::new();
    let changes: [fn(&mut Review); 4] = [
        |review| review.source.result[0] ^= 1,
        |review| review.carried.converted_state[0] ^= 1,
        |review| review.carried.obligations[0] ^= 1,
        |review| review.release_sha256[0] ^= 1,
    ];
    for change in changes {
        let own = ran.review.clone();
        change(&mut ran.review);
        ran.refused("differ from this seat");
        ran.review = own;
    }
    ran.evidence().unwrap();
}

/// The choices bind the signed files of operations 1 and 3, so both come first.
#[test]
fn operation_2_is_refused_without_operations_1_and_3() {
    let (_tmp, local) = private();
    let missing = |name: &str, operation: u8| {
        let error = earlier(&local, name, RECEIPT_LIMIT, operation).unwrap_err();
        assert!(
            error
                .to_string()
                .starts_with(&format!("operation {operation} comes first, {name}")),
            "{error}"
        );
    };
    missing(RECEIPT, 1);
    missing(consent::RECORD, 3);
    missing(disposition::RECORD, 3);
    write(&local, RECEIPT, b"signed");
    assert_eq!(
        earlier(&local, RECEIPT, RECEIPT_LIMIT, 1).unwrap(),
        b"signed"
    );
    let (mut review, _) = example();
    review.runtime_certificate_sha256 = [0; 32];
    let error = review.signing_bytes().unwrap_err().to_string();
    assert!(error.starts_with("operation 1 comes first"), "{error}");
}

/// Working choice, owner decision 21. `choose` is the only way to a request and to an approval,
/// and it takes every value about the State from `verify_target`. The World below has no
/// readable offline tables, so the check of the offline money refuses it. Without the call,
/// `verify_target` would go on and refuse the missing converted State with another text.
#[test]
fn no_request_exists_before_the_offline_money_is_checked() {
    let (_tmp, local) = private();
    let snapshot = br#"{"world":{"offline":"unreadable"}}"#;
    write(&local, "source.snapshot", snapshot);
    let (mut review, _) = example();
    review.source.snapshot_sha256 = sha(snapshot);
    let release = release::example(21, 22, 5);
    let first = Programs {
        descriptor: &release,
        evidence: &[],
    };
    let refusal = |local: &Path| {
        verify_target(
            local,
            &review.source,
            (&review.carried, &BTreeSet::new()),
            first,
            &review.source.committee,
        )
        .err()
        .expect("this State has no converted snapshot either")
        .to_string()
    };
    let expected = offline_money::check_snapshot(snapshot, Accepted::Nothing)
        .err()
        .expect("unreadable offline tables")
        .to_string();
    assert!(expected.contains("offline_money"), "{expected}");
    assert_eq!(refusal(&local), expected);
    // The list comes from this folder. A damaged one is refused before anything else.
    write(&local, offline_money::RECORD, b"not a row\n");
    let damaged = offline_money::parse("not a row\n").unwrap_err().to_string();
    assert_ne!(damaged, expected);
    assert_eq!(refusal(&local), damaged);
}

/// The real case: readable tables, 52.12 and 1 open. Without the list no request exists. With
/// the exact list the check passes, and the missing converted State is the next refusal.
#[test]
fn no_request_exists_while_open_money_is_not_accepted_exactly() {
    use offline_money::fixture;
    let (_tmp, local) = private();
    let snapshot = fixture::open_world().0.snapshot();
    write(&local, "source.snapshot", &snapshot);
    let (mut review, _) = example();
    review.source.snapshot_sha256 = sha(&snapshot);
    let release = release::example(21, 22, 5);
    let first = Programs {
        descriptor: &release,
        evidence: &[],
    };
    let refusal = || {
        verify_target(
            &local,
            &review.source,
            (&review.carried, &BTreeSet::new()),
            first,
            &review.source.committee,
        )
        .err()
        .expect("this State has no converted snapshot either")
        .to_string()
    };
    let text = refusal();
    assert!(text.starts_with("offline_money_refused=1711"), "{text}");
    write(
        &local,
        offline_money::RECORD,
        fixture::file(&fixture::exact()).as_bytes(),
    );
    let text = refusal();
    assert!(!text.contains("offline_money"), "{text}");
}

/// `reconcile` compares both States and gives the digests. [`verify_target`] does not compare
/// again. It must read exactly the texts that were compared, and not a file that came later.
#[test]
fn a_state_that_changed_after_the_comparison_is_refused() {
    let (_tmp, local) = private();
    let snapshot = offline_money::fixture::settled_world().snapshot();
    write(&local, "source.snapshot", &snapshot);
    write(&local, CONVERTED, b"the converted State that was compared");
    let (mut review, _) = example();
    review.source.snapshot_sha256 = sha(&snapshot);
    review.carried.source_snapshot = sha(&snapshot);
    review.carried.converted_state = sha(b"the converted State that was compared");
    let release = release::example(21, 22, 5);
    let first = Programs {
        descriptor: &release,
        evidence: &[],
    };
    let refusal = || {
        verify_target(
            &local,
            &review.source,
            (&review.carried, &BTreeSet::new()),
            first,
            &review.source.committee,
        )
        .err()
        .expect("this text is no State")
        .to_string()
    };
    // The compared text passes this point. It is refused later, because it is no State.
    let text = refusal();
    assert!(text.starts_with("candidate cold restore refused"), "{text}");
    write(&local, CONVERTED, b"another converted State");
    assert_eq!(refusal(), "converted snapshot changed during review");
    let other = offline_money::fixture::open_world().0.snapshot();
    write(&local, "source.snapshot", &other);
    assert_eq!(refusal(), "authorization source readback differs");
}
