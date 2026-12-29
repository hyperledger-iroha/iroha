//! Fixed bytes of the signed objects, for the programs in other languages that read them.
//!
//! The file `vectors.json` beside this one holds the bytes. The verifiers in JavaScript and
//! `seat-sign.py` read the same file, so both sides find a field that one of them reads at
//! another place before a real object exists.
//!
//! The keys come from fixed seeds. Each 32-byte value is one byte repeated and stands for one
//! thing, so a shift by one field changes a value. Where two objects must name the same thing,
//! they do: these objects belong to one synthetic cut.
//!
//! Only [`print_the_vectors`] produces the file. Nobody writes bytes into it by hand.
use iroha_adoption_import::taira_cut::{
    OfflineRemainder, SignedList,
    release::{Release, SourceRecord},
    requests::{RuntimeCertificate, SuccessorApproval},
};
use iroha_data_model::{
    runtime::definition::DefinitionId,
    sumeragi_finality::taira_history::migration::TairaMigrationCertificateV1,
};

use super::*;

const FILE: &str = include_str!("vectors.json");
const EMPTY: &str = "NOT PRODUCED YET";
const COMMAND: &str = "cargo test --locked --offline -p iroha_adoption_import \
    --features seat-sign --bin taira-seat-sign -- --exact --ignored --nocapture \
    cut_tests::vectors::print_the_vectors";
const BEGIN: &str = "-----BEGIN vectors.json-----";
const END: &str = "-----END vectors.json-----";

/// One object in its exact bytes.
#[derive(Debug, PartialEq, Eq)]
struct Vector {
    name: &'static str,
    /// The file that holds this object at the cut.
    file: &'static str,
    bytes: Vec<u8>,
    /// What the seat signer shows for it. Empty for an object that no seat signs directly.
    lines: Vec<String>,
}

fn release() -> Vec<u8> {
    let release = Release {
        network: TAIRA_NETWORK_ID_V1,
        validator: "iroha3d_taira".to_owned(),
        image_size: 123_456_789,
        image_sha256: [81; 32],
        build_sha256: [82; 32],
        source: SourceRecord {
            record_sha256: [83; 32],
            commit: "1".repeat(40),
            tree: "2".repeat(40),
            signer: "A".repeat(40),
            features_sha256: [84; 32],
            seat_signer_sha256: [85; 32],
            cut_run_sha256: [86; 32],
            verify_history_sha256: [92; 32],
            cut_transactions_sha256: [93; 32],
        },
        review_sha256: [87; 32],
        runtime_release: [66; 32],
        selection: SelectionId([63; 32]),
        selection_sha256: [88; 32],
        published_sha256: [89; 32],
        controllers: DefinitionId([90; 32]),
        keyed_schema: [91; 32],
        stock_selected: false,
    };
    norito::encode_canonical(&release).unwrap()
}

/// Choices in which no two values that mean different things are equal.
fn chosen(release: &[u8], operation_1: &[u8]) -> SignedChoices {
    let mut choices = choices();
    choices.source.history = [[24; 32], [25; 32], [26; 32], [27; 32]];
    [
        choices.carried.external_index,
        choices.carried.external_receipts,
        choices.carried.all_index,
        choices.carried.all_receipts,
    ] = choices.source.history;
    choices.release_sha256 = sha(release);
    choices.runtime_certificate_sha256 = sha(operation_1);
    // Later choices, so that a reader in another language must not leave the field out.
    choices.replaces = [94; 32];
    choices.refused_triggers = SignedList {
        count: 10_002,
        sha256: [97; 32],
    };
    choices.stopped_sponsorships = SignedList {
        count: 3,
        sha256: [98; 32],
    };
    choices.accepted_offline_remainders = [
        ([20; 32], [21; 32], 100),
        ([28; 32], [29; 32], 1_u128 << 64),
    ]
    .map(|(scheme, asset, units)| OfflineRemainder {
        scheme,
        asset,
        units,
    })
    .to_vec();
    let signatures = signatures(&choices.signing_bytes().unwrap());
    SignedChoices::assemble(choices, signatures).unwrap()
}

fn vectors() -> Vec<Vector> {
    let release = release();
    let runtime = runtime_for(sha(&release));
    let request = RuntimeRequest::from_signing_bytes(&runtime).unwrap();
    let runtime_lines = request.lines();
    let operation_1 = RuntimeCertificate::assemble(request, signatures(&runtime)).unwrap();
    let operation_1 = operation_1.to_bytes().unwrap();
    let signed = chosen(&release, &operation_1);
    let facts = RunFacts {
        choices_sha256: signed.sha256(),
        ..facts()
    };
    let statement = Statement::of(&signed, &facts).message();
    let plan = TairaMigrationPlanV1::from_signing_bytes(&statement).unwrap();
    let certificate = plan.assemble(signatures(&statement)).unwrap();
    // The next release after the one of this cut.
    let later = SuccessorRelease {
        predecessor_approval: signed.sha256(),
        predecessor_release: sha(&release),
        ..SuccessorRelease::from_signing_bytes(&successor()).unwrap()
    };
    let later_lines = later.lines();
    let successor = later.signing_bytes().unwrap();
    let later = SuccessorApproval::assemble(later, signatures(&successor)).unwrap();
    let manifest = manifest().encode();
    let snapshot = signing_digest(&sha(PAYLOAD), &manifest);
    let vector = |name, file, bytes: Vec<u8>, lines| Vector {
        name,
        file,
        bytes,
        lines,
    };
    let bare = Vec::new;
    vec![
        vector("release descriptor", "release.norito", release, bare()),
        vector(
            "operation 1, message",
            "runtime-signing.bin",
            runtime,
            runtime_lines,
        ),
        vector(
            "operation 1, certificate",
            "runtime-certificate.norito",
            operation_1,
            bare(),
        ),
        vector(
            "operation 2, message",
            "commission-request.bin",
            signed.choices().signing_bytes().unwrap(),
            signed.choices().lines(),
        ),
        vector(
            "operation 2, signed choices",
            "authorization.norito",
            signed.to_bytes().unwrap(),
            bare(),
        ),
        vector(
            "facts of the run",
            "run-facts.norito",
            facts.to_bytes().unwrap(),
            facts.lines(),
        ),
        vector(
            "operation 4, evidence",
            "taira-migration-evidence.norito",
            norito::encode_canonical(plan.evidence()).unwrap(),
            bare(),
        ),
        vector(
            "operation 4, message",
            "migration-request.bin",
            statement,
            statement_lines(&plan),
        ),
        vector(
            "operation 4, certificate",
            "taira-migration-certificate.norito",
            certificate.to_bytes().unwrap(),
            bare(),
        ),
        vector(
            "snapshot, payload",
            "snapshot.data",
            PAYLOAD.to_vec(),
            bare(),
        ),
        vector("snapshot, manifest", MANIFEST, manifest, bare()),
        vector(
            "snapshot, message",
            "the 32 bytes that the node signs",
            snapshot.to_vec(),
            bare(),
        ),
        vector(
            "later release, message",
            "successor-request.bin",
            successor,
            later_lines,
        ),
        vector(
            "later release, approval",
            "successor-authorization.norito",
            later.to_bytes().unwrap(),
            bare(),
        ),
    ]
}

/// A JSON string. The texts here need no escape, and this refuses one that would.
fn quoted(text: &str) -> String {
    assert!(!text.contains(['"', '\\']) && !text.contains(char::is_control));
    format!("\"{text}\"")
}

/// The complete text of the file.
fn text(vectors: &[Vector]) -> String {
    let objects: Vec<_> = vectors
        .iter()
        .map(|vector| {
            let lines: Vec<_> = vector
                .lines
                .iter()
                .map(|line| format!("\n        {}", quoted(line)))
                .collect();
            let end = if lines.is_empty() { "" } else { "\n      " };
            format!(
                "    {{\n      \"name\": {},\n      \"file\": {},\n      \"sha256\": {},\n      \
                 \"hex\": {},\n      \"lines\": [{}{end}]\n    }}",
                quoted(vector.name),
                quoted(vector.file),
                quoted(&hex::encode(sha(&vector.bytes))),
                quoted(&hex::encode(&vector.bytes)),
                lines.join(",")
            )
        })
        .collect();
    format!(
        "{{\n  \"about\": {},\n  \"vectors\": [\n{}\n  ]\n}}\n",
        quoted(
            "Fixed bytes of the signed objects of one synthetic cut. No key or value belongs to a \
             live network. The test print_the_vectors in vectors.rs prints this file."
        ),
        objects.join(",\n")
    )
}

/// Another layout, order or name of a field gives other bytes. Then the readers in the other
/// languages must change together with this file.
#[test]
fn the_fixed_bytes_of_the_signed_objects_are_unchanged() {
    assert!(
        !FILE.contains(EMPTY),
        "vectors.json holds no bytes yet. This command prints the file: {COMMAND}"
    );
    let made = text(&vectors());
    for (at, (made, kept)) in made.lines().zip(FILE.lines()).enumerate() {
        assert_eq!(made, kept, "line {} of vectors.json", at + 1);
    }
    assert_eq!(made, FILE);
}

/// Each object is what its name says: the reader that the seats use at the cut accepts it.
#[test]
fn every_fixed_object_opens_with_its_own_reader() {
    let made = vectors();
    // Nothing in the bytes comes from a clock or from chance.
    assert_eq!(vectors(), made);
    let bytes = |name: &str| {
        let mut found = made.iter().filter(|vector| vector.name == name);
        let (Some(one), None) = (found.next(), found.next()) else {
            panic!("expected {name} once");
        };
        one.bytes.as_slice()
    };
    let release = bytes("release descriptor");
    let opened = Release::open(release).unwrap();
    assert_eq!(opened.source.cut_run_sha256, [86; 32]);
    assert_eq!(opened.source.verify_history_sha256, [92; 32]);
    assert_eq!(opened.source.cut_transactions_sha256, [93; 32]);
    let signed = SignedChoices::open(bytes("operation 2, signed choices")).unwrap();
    let choices = Choices::from_signing_bytes(bytes("operation 2, message")).unwrap();
    assert_eq!(signed.choices(), &choices);
    assert_eq!(choices.release_sha256, sha(release));
    assert_eq!(choices.replaces, [94; 32]);
    let facts = RunFacts::open(bytes("facts of the run")).unwrap();
    assert_eq!(facts.choices_sha256, signed.sha256());
    let plan = TairaMigrationPlanV1::from_signing_bytes(bytes("operation 4, message")).unwrap();
    TairaMigrationCertificateV1::verify_bytes(bytes("operation 4, certificate"), &plan).unwrap();
    let evidence = signed.evidence(&facts).unwrap();
    assert_eq!(plan.evidence(), &evidence);
    assert_eq!(
        norito::encode_canonical(&evidence).unwrap(),
        bytes("operation 4, evidence")
    );
    assert_eq!(evidence.target_snapshot, sha(bytes("snapshot, payload")));
    let digest = Sha256::digest(
        [
            b"iroha:snapshot-bundle:v1\0".as_slice(),
            &sha(bytes("snapshot, payload")),
            &sha(bytes("snapshot, manifest")),
        ]
        .concat(),
    );
    assert_eq!(digest.as_slice(), bytes("snapshot, message"));
    let request = RuntimeRequest::from_signing_bytes(bytes("operation 1, message")).unwrap();
    let operation_1 = bytes("operation 1, certificate");
    let certificate = RuntimeCertificate::open(operation_1).unwrap();
    assert_eq!(certificate.request(), &request);
    assert_eq!(choices.runtime_certificate_sha256, sha(operation_1));
    let review = SuccessorRelease::from_signing_bytes(bytes("later release, message")).unwrap();
    let approval = SuccessorApproval::open(bytes("later release, approval")).unwrap();
    assert_eq!(approval.review(), &review);
    assert_eq!(review.predecessor_approval, signed.sha256());
    assert_eq!(review.predecessor_release, sha(release));
    // The file can be printed, and it is no placeholder.
    let text = text(&made);
    assert!(!text.contains(EMPTY));
    assert_eq!(text.matches("\"hex\": ").count(), made.len());
}

/// Print the complete file between two marks. It reads and writes nothing.
#[test]
#[ignore = "prints vectors.json"]
fn print_the_vectors() {
    println!("\n{BEGIN}\n{}{END}", text(&vectors()));
}
