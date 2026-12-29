//! One complete page for each operation, for the programs in other languages that read them.
//!
//! The file `pages.json` beside this one holds the pages. The functions that write the pages at
//! the cut made them, from synthetic choices. The tests of `seat-sign.py`, of the author's script
//! and of the verifiers in JavaScript read the same file, so nobody writes a page by hand that
//! this program would never write (ruling 57).
//!
//! Only [`print_the_pages`] produces the file.
use iroha_adoption_import::taira_cut::{
    RunBlock,
    replaced::EVIDENCE_FILE,
    requests::{RUNTIME_DOMAIN, RuntimeRequest, SuccessorChange, SuccessorRelease},
    transactions::text as entry,
};
use iroha_crypto::{Hash, HashOf};
use iroha_data_model::{
    NetworkId,
    runtime::{definition::SelectionId, lifecycle::ChangeSetId},
    sumeragi_finality::taira_history::{
        TairaEncodingBoundaryV1,
        migration::{TairaMigrationEvidenceV1, TairaMigrationPlanV1},
    },
};

use norito::json::Value;

use super::{super::producer::native::inventory, *};

const FILE: &str = include_str!("pages.json");
const EMPTY: &str = "NOT PRODUCED YET";
const COMMAND: &str = "cargo test --locked --offline -p iroha_adoption_import \
    --features native-successor --bin taira-verify-history -- --exact --ignored --nocapture \
    migration::commission::pages::print_the_pages";
const BEGIN: &str = "-----BEGIN pages.json-----";
const END: &str = "-----END pages.json-----";

/// 27 December 2026, 00:00:00 UTC.
const CREATED_MS: u64 = 1_798_329_600_000;
const HOUR_MS: u64 = 3_600_000;
/// The seed of the account that signs the two transactions.
const PAYER: u8 = 7;

/// One page with everything that lies beside it.
#[derive(Debug, PartialEq, Eq)]
struct Page {
    name: &'static str,
    /// The word in the first line.
    purpose: &'static str,
    request_file: String,
    request: Vec<u8>,
    /// The file with the page, and its text.
    file: String,
    text: String,
    /// The files with every row of a list.
    lists: Vec<(&'static str, String)>,
    /// Other messages that the same person signs with the same page.
    others: Vec<(String, Vec<u8>)>,
}

impl Page {
    fn new(name: &'static str, purpose: &'static str, file: &str, request: Vec<u8>) -> Self {
        Self {
            name,
            purpose,
            request_file: format!("{file}.bin"),
            request,
            file: format!("{file}.txt"),
            text: String::new(),
            lists: Vec::new(),
            others: Vec::new(),
        }
    }

    fn with(mut self, text: String) -> Self {
        self.text = text;
        self
    }
}

/// One release with the evidence about its tests.
struct Package {
    release: Vec<u8>,
    stated: Vec<u8>,
}

impl Package {
    fn new(image: u8, build: u8) -> Self {
        let release = release::example(image, build, 5);
        Self {
            stated: evidence::example(&release),
            release,
        }
    }
}

/// The fields of the request for operation 1 in their order. The node keeps them private, and
/// only a complete old State can fill them.
#[derive(norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::runtime::TairaRuntimeMigrationRequestV1")]
struct Runtime {
    scope: Scope,
    committee: [PublicKey; 4],
    runtime_release: [u8; 32],
    package_sha256: [u8; 32],
    qualification: [u8; 32],
}

#[derive(norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::runtime::TairaRuntimeMigrationScopeV1")]
struct Scope {
    genesis: [u8; 32],
    source_height: u64,
    source_block: [u8; 32],
    source_snapshot_sha256: [u8; 32],
    closed_journal_sha256: [u8; 32],
    first_height: u64,
    predecessor: [u8; 32],
    successor: [u8; 32],
    services: [u8; 32],
    draft_sha256: [u8; 32],
}

fn operation_1(source: &Cut, package: &Package) -> Page {
    let release = Release::open(&package.release).unwrap();
    let request = Runtime {
        scope: Scope {
            genesis: source.network,
            source_height: source.height,
            source_block: source.block,
            source_snapshot_sha256: source.snapshot_sha256,
            closed_journal_sha256: [61; 32],
            first_height: source.height + 1,
            predecessor: [62; 32],
            successor: release.selection.0,
            services: [64; 32],
            draft_sha256: [65; 32],
        },
        committee: source.committee.clone(),
        runtime_release: release.runtime_release,
        package_sha256: sha(&package.release),
        qualification: sha(&package.stated),
    };
    let request = norito::encode_canonical_with_prefix(&request, RUNTIME_DOMAIN).unwrap();
    let text = authorization::explain(
        &RuntimeRequest::from_signing_bytes(&request)
            .unwrap()
            .lines(),
        sha(&request),
        &Evidence::open(&package.stated, &package.release).unwrap(),
    );
    Page::new("operation 1", "runtime", "runtime-signing", request).with(text)
}

/// Write one of the two transactions of the owner, made `hours` after [`CREATED_MS`]. It lives
/// for 24 hours, because the network accepts no more.
fn sign_transaction(local: &Path, position: Position, package: &Package, hours: u64) {
    let commit = release::source(&package.release).unwrap().commit;
    let created = CREATED_MS + hours * HOUR_MS;
    let signed = tests::lasting(entry(position, &commit), created, 24 * HOUR_MS);
    let name = match position {
        Position::First => TRANSACTION_FILES[0],
        Position::Second => TRANSACTION_FILES[1],
    };
    tests::write(local, name, &signed.encode_wire_v1().unwrap());
}

/// What the check of the converted State would report, with rows in all five lists. The old
/// States of the lists are small and not the same one.
fn target(review: &Choices, local: &Path) -> Target {
    use offline_money::fixture;
    let accepted = fixture::file(&fixture::exact());
    tests::write(local, offline_money::RECORD, accepted.as_bytes());
    let snapshot = fixture::open_world().0.snapshot();
    let [proposals, rows] = archived::tests::example(&lists::tests::address(PAYER));
    Target {
        receipt: review.runtime_certificate_sha256,
        dispositions: review.dispositions_sha256,
        treatment: disposition::tests::example(),
        reservations: review.reservations,
        money: given_up(local, &snapshot).unwrap(),
        lists: [returned_stakes::tests::example(), proposals, rows],
    }
}

/// The page and the choices, made as `commission-request` makes them from the files of LOCAL.
fn operation_2(name: &'static str, local: &Path, package: &Package) -> (Page, Chosen) {
    let (review, _) = tests::example();
    let pair = inventory::fixture::pair();
    let rows = inventory::compare(&pair.source, &pair.target, &pair.required, &pair.npos).unwrap();
    let target = target(&review, local);
    let chain = Chain::open(local, &package.release).unwrap();
    let carried = (review.carried, rows.lines);
    // In this synthetic State the accounts named in the rows come from the transactions.
    let chosen = combine(
        local,
        &chain,
        review.source,
        carried,
        review.lanes,
        target,
        BTreeSet::new(),
    )
    .unwrap();
    let request = chosen.choices.signing_bytes().unwrap();
    let text = explain(&chosen, &package.release, &request).unwrap();
    let mut page = Page::new(name, "release", "commission-request", request).with(text);
    for list in chosen.target.lists() {
        let (file, bytes) = list.file();
        let rows = String::from_utf8(bytes.to_vec()).unwrap();
        page.lists.push((file, rows));
    }
    (page, chosen)
}

fn operation_3() -> Page {
    let (id, [message, manifest], text) = consent::tests::request_example();
    let mut page = Page::new("operation 3", "author", &id, message).with(text);
    page.others = vec![(format!("{id}.manifest.bin"), manifest)];
    page
}

/// The fields of the statement of operation 4 in their order. The data model keeps them private,
/// and only its own walk through the archive can fill them.
#[derive(norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::sumeragi_finality::TairaCutStatementV1")]
struct Statement {
    boundary: TairaEncodingBoundaryV1,
    source_consensus: [u8; 32],
    source_execution_world: [u8; 32],
    source_state: [u8; 32],
    committee: [PublicKey; 4],
    evidence: TairaMigrationEvidenceV1,
}

const STATEMENT_DOMAIN: &[u8] = b"iroha:taira:monetary-migration:attest:v1\0";

fn hash<T>(bytes: [u8; 32]) -> HashOf<T> {
    HashOf::from_untyped_unchecked(Hash::prehashed(bytes))
}

/// The run finished an A+1 of the replaced choices and then made the A+2 of the present ones.
fn operation_4(signed: &SignedChoices, allowed: &AllowedTransactions) -> Page {
    let source = signed.choices().source.clone();
    let facts = RunFacts {
        choices_sha256: signed.sha256(),
        first: RunBlock {
            height: source.height + 1,
            block: [41; 32],
            result: [42; 32],
        },
        second: RunBlock {
            height: source.height + 2,
            block: [43; 32],
            result: [44; 32],
        },
        target_snapshot: [45; 32],
        published_target: [46; 32],
        target_context: [47; 32],
    };
    let statement = Statement {
        boundary: TairaEncodingBoundaryV1 {
            network: NetworkId::from_genesis_hash(hash(source.network)),
            foundation_height: source.foundation_height,
            foundation_block: hash(source.foundation_block),
            last_archived: source.height,
            archived_block: hash(source.block),
            archived_result: source.result,
            current_block: hash(facts.first.block),
            current_result: facts.first.result,
        },
        source_consensus: source.consensus,
        source_execution_world: source.execution_world,
        source_state: source.post_state,
        committee: source.committee,
        evidence: signed.evidence(&facts).unwrap(),
    };
    let prefix = [STATEMENT_DOMAIN, TAIRA_CHAIN_ID_V1.as_bytes()].concat();
    let request = norito::encode_canonical_with_prefix(&statement, &prefix).unwrap();
    let plan = TairaMigrationPlanV1::from_signing_bytes(&request).unwrap();
    let [first, second] = [facts.first, facts.second].map(|made| allowed.at(made.height));
    let carried = [first[1], second[0]];
    let text = explain_facts(&statement_lines(&plan), sha(&request), &carried);
    Page::new("operation 4", "migration", "migration-request", request).with(text)
}

/// The next release after the one of the present choices.
fn later_release(signed: &SignedChoices, running: &Package) -> Page {
    let choices = signed.choices();
    let after = choices.source.height + 2;
    let review = SuccessorRelease {
        network: TAIRA_NETWORK_ID_V1,
        committee: choices.source.committee.clone(),
        predecessor_approval: signed.sha256(),
        predecessor_release: sha(&running.release),
        release: sha(&Package::new(25, 26).release),
        active: SelectionId([5; 32]),
        change: Some(SuccessorChange {
            id: ChangeSetId([75; 32]),
            sha256: [76; 32],
            effective_height: after + 500,
        }),
        after,
    };
    let request = review.signing_bytes().unwrap();
    let text = successor::explain(&review, &request);
    Page::new("later release", "successor", "successor-request", request).with(text)
}

/// The pages in the order of the cut. The second choices bring corrected programs and a new
/// transaction for A+1.
fn pages() -> Vec<Page> {
    let (_tmp, local) = tests::private();
    let (review, keys) = tests::example();
    let [one, two] = [Package::new(21, 22), Package::new(23, 24)];
    tests::write(&local, EVIDENCE_FILE, &one.stated);
    for position in [Position::First, Position::Second] {
        sign_transaction(&local, position, &one, 0);
    }
    let operation_1 = operation_1(&review.source, &one);
    let (first, chosen) = operation_2("operation 2, first choices", &local, &one);

    let old = tests::signed(&chosen.choices, &keys);
    tests::put_link(&local, &old, &one.release, &one.stated);
    tests::write(&local, EVIDENCE_FILE, &two.stated);
    sign_transaction(&local, Position::First, &two, 6);
    let (second, chosen) = operation_2("operation 2, replacing choices", &local, &two);
    let signed = tests::signed(&chosen.choices, &keys);
    vec![
        operation_1,
        first,
        second,
        operation_3(),
        operation_4(&signed, &chosen.allowed),
        later_release(&signed, &two),
    ]
}

fn quoted(text: &str) -> String {
    norito::json::to_json(&text.to_owned()).unwrap()
}

/// `"key": [` with one line for each item, and an empty list on the line of its key.
fn array(items: impl IntoIterator<Item = String>, indent: &str) -> String {
    let items: Vec<_> = items
        .into_iter()
        .map(|item| format!("\n{indent}  {item}"))
        .collect();
    if items.is_empty() {
        return "[]".to_owned();
    }
    format!("[{}\n{indent}]", items.join(","))
}

/// The complete text of the file.
fn text(pages: &[Page]) -> String {
    let digest = |bytes: &[u8]| quoted(&hex::encode(sha(bytes)));
    let lines = |text: &str, indent: &str| array(text.lines().map(quoted), indent);
    let objects = pages.iter().map(|page| {
        let lists = page.lists.iter().map(|(file, text)| {
            format!(
                "{{\n          \"file\": {},\n          \"sha256\": {},\n          \"lines\": {}\n        }}",
                quoted(file),
                digest(text.as_bytes()),
                lines(text, "          ")
            )
        });
        let others = page.others.iter().map(|(file, bytes)| {
            format!(
                "{{\n          \"file\": {},\n          \"sha256\": {},\n          \"hex\": {}\n        }}",
                quoted(file),
                digest(bytes),
                quoted(&hex::encode(bytes))
            )
        });
        let fields = [
            ("name", quoted(page.name)),
            ("purpose", quoted(page.purpose)),
            ("request_file", quoted(&page.request_file)),
            ("request_sha256", digest(&page.request)),
            ("request_hex", quoted(&hex::encode(&page.request))),
            ("page_file", quoted(&page.file)),
            ("page_sha256", digest(page.text.as_bytes())),
            ("page", lines(&page.text, "      ")),
            ("lists", array(lists, "      ")),
            ("other_requests", array(others, "      ")),
        ];
        let fields: Vec<_> = fields
            .iter()
            .map(|(name, value)| format!("      \"{name}\": {value}"))
            .collect();
        format!("{{\n{}\n    }}", fields.join(",\n"))
    });
    format!(
        "{{\n  \"about\": {},\n  \"pages\": {}\n}}\n",
        quoted(
            "One complete page for each operation of one synthetic cut. No key or value belongs to \
             a live network. The test print_the_pages in pages.rs prints this file."
        ),
        array(objects, "  ")
    )
}

/// Another word on a page gives another file. Then the readers in the other languages must
/// change together with this file.
#[test]
fn the_pages_for_the_other_languages_are_unchanged() {
    assert!(
        !FILE.contains(EMPTY),
        "pages.json holds no pages yet. This command prints the file: {COMMAND}"
    );
    let made = text(&pages());
    for (at, (made, kept)) in made.lines().zip(FILE.lines()).enumerate() {
        assert_eq!(made, kept, "line {} of pages.json", at + 1);
    }
    assert_eq!(made, FILE);
}

/// The lines that the seat signer shows for a request. An author has no seat signer.
fn signer_lines(page: &Page) -> Vec<String> {
    let request = page.request.as_slice();
    match page.purpose {
        "runtime" => RuntimeRequest::from_signing_bytes(request).unwrap().lines(),
        "release" => Choices::from_signing_bytes(request).unwrap().lines(),
        "migration" => statement_lines(&TairaMigrationPlanV1::from_signing_bytes(request).unwrap()),
        "successor" => SuccessorRelease::from_signing_bytes(request)
            .unwrap()
            .lines(),
        "author" => Vec::new(),
        other => panic!("another purpose: {other}"),
    }
}

/// Everything that a script may expect of a page and of the files beside it.
#[test]
fn every_page_names_its_request_and_its_lists() {
    let made = pages();
    // Nothing on a page comes from a clock or from chance.
    assert_eq!(pages(), made);
    let names: Vec<_> = made.iter().map(|page| (page.name, page.purpose)).collect();
    assert_eq!(
        names,
        [
            ("operation 1", "runtime"),
            ("operation 2, first choices", "release"),
            ("operation 2, replacing choices", "release"),
            ("operation 3", "author"),
            ("operation 4", "migration"),
            ("later release", "successor"),
        ]
    );
    for page in &made {
        let head = page_head(page.purpose, sha(&page.request));
        let signer = signer_lines(page);
        let mut start = vec![head];
        start.extend_from_slice(&signer);
        let start = start.join("\n") + "\n";
        assert!(page.text.starts_with(&start), "{}", page.text);
        if !signer.is_empty() {
            assert!(page.text[start.len()..].starts_with('\n'), "{}", page.name);
        }
        assert!(page.text.ends_with('\n') && !page.text.ends_with("\n\n"));
        let hidden = |sign: char| sign.is_control() && sign != '\n';
        assert!(!page.text.contains(hidden), "{}", page.name);
        let own = page.text.lines().count() - 1 - signer.len();
        assert!(own <= PAGE_LINES, "{}: {own} lines", page.name);
        let digest = hex::encode(sha(&page.request));
        assert!(page.text.matches(&digest).count() >= 2, "{}", page.name);
        // The digest of each list on the page is the one of its file.
        assert_eq!(
            page.lists.len(),
            if page.purpose == "release" { 5 } else { 0 }
        );
        for (file, text) in &page.lists {
            let digest = hex::encode(sha(text.as_bytes()));
            let lines = format!("_sha256={digest}\n  Complete list: {file}\n");
            assert_eq!(page.text.matches(&lines).count(), 1, "{file}");
            assert!(!text.is_empty(), "{file} shows no row");
        }
        for (file, bytes) in &page.others {
            assert!(page.text.contains(file) && page.text.contains(&hex::encode(sha(bytes))));
        }
    }
    // The two signed lists are the last two files.
    for page in &made[1..3] {
        let choices = Choices::from_signing_bytes(&page.request).unwrap();
        let signed = [choices.refused_triggers, choices.stopped_sponsorships];
        for (signed, (file, text)) in signed.iter().zip(&page.lists[3..]) {
            assert_eq!(signed.sha256, sha(text.as_bytes()), "{file}");
            let count = u32::try_from(text.lines().count()).unwrap();
            assert_eq!(signed.count, count, "{file}");
        }
        assert!(
            page.text
                .contains("  ACCOUNT THAT PAYS FOR A+1 AND A+2, one by one:\n")
        );
        assert!(page.text.contains(" (named by somebody else)\n"));
        // The transaction for A+2 is the older one, so its end counts on both pages.
        assert!(
            page.text
                .contains("\nThe run refuses both transactions from 2026-12-27 18:00:00 UTC")
        );
    }
    let [first, second] = [&made[1], &made[2]].map(|page| page.text.as_str());
    let replaced = "\nTHESE CHOICES REPLACE EARLIER ONES";
    assert!(!first.contains(replaced) && second.contains(replaced));
    assert!(second.contains("AN OLD BLOCK MAY STILL BE FINISHED."));
    // The file can be printed, and it is no placeholder.
    let text = text(&made);
    assert!(!text.contains(EMPTY));
    let read: Value = norito::json::from_str(&text).unwrap();
    let read = read.get("pages").and_then(Value::as_array).unwrap();
    assert_eq!(read.len(), made.len());
    for (read, page) in read.iter().zip(&made) {
        let lines = read.get("page").and_then(Value::as_array).unwrap();
        let lines: Vec<_> = lines.iter().map(|line| line.as_str().unwrap()).collect();
        assert_eq!(lines.join("\n") + "\n", page.text);
    }
}

/// Print the complete file between two marks. It writes nothing beside its temporary folder.
#[test]
#[ignore = "prints pages.json"]
fn print_the_pages() {
    println!("\n{BEGIN}\n{}{END}", text(&pages()));
}
