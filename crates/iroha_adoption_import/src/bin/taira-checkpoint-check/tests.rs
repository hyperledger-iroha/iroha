//! The handoff in front of a checkpoint. All keys and values here are synthetic.
//!
//! No test can use the real handoff, because only the four validators can sign it. A checkpoint
//! that loads is tested in `iroha_data_model`, where synthetic blocks above a cut exist. There a
//! second certified block A+2 exists too. Here its values stand in the summary of the file.

use super::*;
use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair, Signature};
use iroha_data_model::{
    NetworkId,
    block::BlockHeader,
    sumeragi_finality::{
        pq::{TAIRA_CHAIN_ID_V1, TAIRA_NETWORK_ID_V1},
        taira_history::{
            TairaEncodingBoundaryV1,
            migration::{FOUNDATION_BLOCK, FOUNDATION_HEIGHT, TairaMigrationEvidenceV1},
        },
    },
};

const STATEMENT_DOMAIN: &[u8] = b"iroha:taira:monetary-migration:attest:v1\0";
const LAST_ARCHIVED: u64 = 22_600;

/// The fields of the statement in their order. The data model keeps them private, and only its
/// own walk through the archive can fill them. This copy writes the same bytes.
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

fn hash<T>(bytes: [u8; 32]) -> HashOf<T> {
    HashOf::from_untyped_unchecked(Hash::prehashed(bytes))
}

fn keys() -> [KeyPair; 4] {
    [1, 2, 3, 4].map(|seed| KeyPair::from_seed(vec![seed; 32], Algorithm::BlsNormal))
}

fn boundary() -> TairaEncodingBoundaryV1 {
    TairaEncodingBoundaryV1 {
        network: NetworkId::from_genesis_hash(hash(TAIRA_NETWORK_ID_V1)),
        foundation_height: FOUNDATION_HEIGHT,
        foundation_block: hash(FOUNDATION_BLOCK),
        last_archived: LAST_ARCHIVED,
        archived_block: hash([11; 32]),
        archived_result: [12; 32],
        current_block: hash([13; 32]),
        current_result: [14; 32],
    }
}

/// The block A+2 that the four validators signed in the evidence, and its result.
fn second() -> (HashOf<BlockHeader>, [u8; 32]) {
    (hash([21; 32]), [22; 32])
}

/// The statement of the handoff over `boundary`, as the file that each validator signs.
fn request(boundary: TairaEncodingBoundaryV1, committee: [PublicKey; 4]) -> Vec<u8> {
    let statement = Statement {
        boundary,
        source_consensus: [15; 32],
        source_execution_world: [16; 32],
        source_state: [17; 32],
        committee,
        evidence: TairaMigrationEvidenceV1 {
            source_snapshot: [1; 32],
            published_source: [2; 32],
            monetary_rows: [3; 32],
            external_index: [4; 32],
            external_receipts: [5; 32],
            all_index: [6; 32],
            all_receipts: [7; 32],
            obligations: [8; 32],
            authorization: [9; 32],
            release: [10; 32],
            target_snapshot: [18; 32],
            published_target: [19; 32],
            target_context: [20; 32],
            successor_block: second().0,
            successor_result: second().1,
            reservations_count: 87,
            reservations_sha256: [23; 32],
        },
    };
    let prefix = [STATEMENT_DOMAIN, TAIRA_CHAIN_ID_V1.as_bytes()].concat();
    norito::encode_canonical_with_prefix(&statement, &prefix).unwrap()
}

fn public(keys: &[KeyPair; 4]) -> [PublicKey; 4] {
    keys.each_ref().map(|key| key.public_key().clone())
}

fn certificate(request: &[u8], keys: &[KeyPair; 4]) -> Vec<u8> {
    let signatures = keys
        .each_ref()
        .map(|key| Signature::new(key.private_key(), request));
    TairaMigrationPlanV1::from_signing_bytes(request)
        .unwrap()
        .assemble(signatures)
        .unwrap()
        .to_bytes()
        .unwrap()
}

#[test]
fn the_boundary_comes_only_from_a_handoff_that_all_four_validators_signed() {
    let keys = keys();
    let validators = public(&keys);
    let request_bytes = request(boundary(), validators.clone());
    let signed = certificate(&request_bytes, &keys);
    let handoff = signed_handoff(&request_bytes, &signed, &validators).unwrap();
    assert_eq!(*handoff.boundary(), boundary());
    let evidence = handoff.evidence();
    assert_eq!(
        (evidence.successor_block, evidence.successor_result),
        second()
    );

    // A certificate over another boundary, or over the same one with other keys.
    let mut other = boundary();
    other.archived_result[0] ^= 1;
    let other = request(other, validators.clone());
    assert!(signed_handoff(&request_bytes, &certificate(&other, &keys), &validators).is_err());
    assert!(signed_handoff(&other, &signed, &validators).is_err());
    let mut reordered = validators.clone();
    reordered.swap(0, 1);
    assert!(signed_handoff(&request_bytes, &signed, &reordered).is_err());
    assert!(signed_handoff(&request_bytes, &signed, &validators[..3]).is_err());

    for damaged in [&signed[..signed.len() - 1], &[], request_bytes.as_slice()] {
        assert!(signed_handoff(&request_bytes, damaged, &validators).is_err());
    }
    for damaged in [
        &request_bytes[1..],
        &request_bytes[..request_bytes.len() - 1],
        &[],
    ] {
        assert!(signed_handoff(damaged, &signed, &validators).is_err());
    }
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn four_other_keys_cannot_stand_for_the_validators_of_the_network() {
    let archive = taira_genesis::archive();
    let validators = genesis_validators(&archive).unwrap();
    assert_eq!(validators.len(), 4);
    // Complete and correctly signed, but by keys that block 1 does not name.
    let keys = keys();
    let request = request(boundary(), public(&keys));
    let certificate = certificate(&request, &keys);
    let refused = "other validators than block 1";
    let error = signed_handoff(&request, &certificate, &validators).unwrap_err();
    assert!(error.to_string().contains(refused), "{error}");
    // The program itself compares with block 1, and not with the keys in the statement.
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().canonicalize().unwrap();
    let files = [&b"checkpoint"[..], &request, &certificate]
        .into_iter()
        .enumerate()
        .map(|(place, bytes)| {
            let path = root.join(place.to_string());
            std::fs::write(&path, bytes).unwrap();
            path.into_os_string()
        })
        .collect::<Vec<_>>();
    assert!(run(files.iter().cloned()).is_err());
    std::fs::copy(archive.join("1.norito"), folder.path().join("1.norito")).unwrap();
    let error = run(files.into_iter()).unwrap_err();
    assert!(error.to_string().contains(refused), "{error}");
}

/// A complete handoff over [`boundary`] and [`second`], signed by all four validators.
fn handoff() -> TairaMigrationPlanV1 {
    let keys = keys();
    let request = request(boundary(), public(&keys));
    signed_handoff(&request, &certificate(&request, &keys), &public(&keys)).unwrap()
}

/// What the program finds in a file with its tip `above` blocks over A. The values are
/// synthetic, so no file carries them.
fn found(above: u64, committee_fixed_by_boundary: bool) -> TairaCheckpointSummaryV1 {
    TairaCheckpointSummaryV1 {
        boundary: boundary(),
        height: LAST_ARCHIVED + above,
        block_hash: hash([25; 32]),
        result: [26; 32],
        context_id: Hash::prehashed([27; 32]),
        epoch: 6,
        epoch_last_height: 25_200,
        committee: public(&keys()).to_vec(),
        committee_fixed_by_boundary,
        second_current: (2..=4).contains(&above).then(second),
    }
}

/// The values of the file itself, as running validators would name them.
fn tip(found: &TairaCheckpointSummaryV1) -> ComparedTip {
    ComparedTip {
        height: found.height,
        block_hash: *found.block_hash.as_ref(),
        context_id: *found.context_id.as_ref(),
    }
}

fn ending(found: &TairaCheckpointSummaryV1, compared: Option<&ComparedTip>) -> (String, u8) {
    let (text, code) = report(b"file", &handoff(), found, compared).unwrap();
    assert!(text.ends_with('\n'));
    (text.lines().next_back().unwrap().to_owned(), code)
}

/// The whole way from what a file holds to the last line and the exit code.
#[test]
fn a_tip_that_the_handoff_does_not_prove_never_ends_as_proven() {
    for (above, committee_fixed, proven) in [
        // The four signed the block and the result of A+1 and of A+2.
        (1, true, true),
        (2, true, true),
        // The committee must be the fixed one, because the handoff does not name A+3.
        (3, true, true),
        (3, false, false),
        // The committee is right, but no signed header in the file names A+2.
        (4, true, false),
        (5, true, false),
        (4, false, false),
        (2_700, false, false),
    ] {
        let found = found(above, committee_fixed);
        let compared = tip(&found);
        let (line, codes) = if proven {
            (PROVEN, [0, 0])
        } else {
            (COMPARE, [3, 0])
        };
        // The option changes the exit code only. The program did not see the comparison.
        for (compared, code) in [None, Some(&compared)].into_iter().zip(codes) {
            assert_eq!(
                ending(&found, compared),
                (line.to_owned(), code),
                "A+{above}, {committee_fixed}"
            );
        }
    }
    // A tip of A+3 without the block below it cannot come from a file, and proves nothing.
    let mut without = found(3, true);
    without.second_current = None;
    assert_eq!(ending(&without, None), (COMPARE.to_owned(), 3));

    // A script tells the two apart by the first word, and neither line contains the other word.
    assert!(PROVEN.starts_with("PROVEN: ") && !PROVEN.contains("COMPARE"));
    assert!(COMPARE.starts_with("COMPARE: ") && !COMPARE.contains("PROVEN"));
    assert!(COMPARE.contains("does not prove the tip"));
    assert!(COMPARE.contains("two independent validators. That comparison decides."));
    // The four can also have signed the handoff of a cut that is not in force.
    assert!(PROVEN.contains("a cut that was given up"));
    assert!(PROVEN.contains("ask two running validators of different operators for the hash"));
    for line in [PROVEN, COMPARE] {
        assert!(!line.contains('\n') && !line.contains("  "), "{line}");
    }
    // The facts above that line never start with one of the two words.
    for fixed in [true, false] {
        let facts = describe(b"file", &found(5, fixed)).unwrap();
        assert!(facts.contains(&format!("committee_fixed_by_boundary={fixed}\n")));
        assert!(
            facts
                .lines()
                .all(|line| !line.starts_with("PROVEN") && !line.starts_with("COMPARE"))
        );
    }
}

/// All four validators signed the handoff completely, and three of them certified another A+2.
/// Every other check of the file passes, because the boundary ends at A+1.
#[test]
fn another_certified_second_block_than_the_signed_one_is_refused() {
    let handoff = handoff();
    let (block, result) = second();
    let mut other_result = result;
    other_result[0] ^= 1;
    for above in 2..=4 {
        let honest = found(above, true);
        report(b"file", &handoff, &honest, None).unwrap();
        for other in [(hash([28; 32]), result), (block, other_result)] {
            let mut changed = honest.clone();
            changed.second_current = Some(other);
            // The comparison of the caller cannot repair this either.
            for compared in [None, Some(&tip(&changed))] {
                let error = report(b"file", &handoff, &changed, compared).unwrap_err();
                assert_eq!(error.to_string(), OTHER_SECOND_BLOCK, "A+{above}");
            }
        }
    }
    // A summary under another boundary than the signed one never reaches the output.
    let mut foreign = found(1, true);
    foreign.boundary.current_result[0] ^= 1;
    let error = report(b"file", &handoff, &foreign, None).unwrap_err();
    assert!(error.to_string().contains("another boundary"), "{error}");
}

#[test]
fn the_compared_tip_must_be_the_tip_of_the_file() {
    type Change = fn(&mut ComparedTip);
    let changes: [(&str, Change); 3] = [
        ("height", |tip| tip.height += 1),
        ("block_hash", |tip| tip.block_hash[0] ^= 1),
        // An honest block under a committee of the exporter has the right height and hash.
        ("context_id", |tip| tip.context_id[0] ^= 1),
    ];
    for found in [found(3, true), found(2_700, false)] {
        for (name, change) in changes {
            let mut compared = tip(&found);
            change(&mut compared);
            let error = report(b"file", &handoff(), &found, Some(&compared)).unwrap_err();
            assert!(
                error.to_string().ends_with(&format!("named: {name}")),
                "{error}"
            );
        }
    }
}

#[test]
fn only_one_known_option_and_exactly_three_files_are_accepted() {
    let parse = |given: &[&str]| arguments(given.iter().map(OsString::from));
    let files = ["checkpoint", "request", "certificate"];
    let without = parse(&files).unwrap();
    assert_eq!(without.files, files.map(OsString::from));
    assert_eq!(without.compared, None);
    let (block, context) = (hex::encode([25; 32]), hex::encode_upper([27; 32]));
    let option = [TIP_COMPARED, "22605", block.as_str(), context.as_str()];
    let compared = Some(ComparedTip {
        height: 22_605,
        block_hash: [25; 32],
        context_id: [27; 32],
    });
    for place in 0..=files.len() {
        let mut given = files.to_vec();
        given.splice(place..place, option);
        let parsed = parse(&given).unwrap();
        assert_eq!(parsed.files, files.map(OsString::from));
        assert_eq!(parsed.compared, compared);
    }
    // The option alone is a promise and no comparison. It takes nothing on trust.
    let with = |option: &[&str]| parse(&[option, &files].concat());
    for refused in [
        with(&[TIP_COMPARED]),
        with(&option[..3]),
        with(&[&option[..], &option].concat()),
        with(&[TIP_COMPARED, "tip", option[2], option[3]]),
        with(&[TIP_COMPARED, option[1], &block[..62], option[3]]),
        with(&[TIP_COMPARED, option[1], option[2], "context"]),
        with(&["--tip"]),
        with(&["another"]),
        parse(&files[..2]),
        parse(&["checkpoint", "request", TIP_COMPARED]),
    ] {
        assert_eq!(refused.unwrap_err().to_string(), USAGE);
    }
}

#[test]
fn the_eight_printed_values_are_the_boundary_of_the_file() {
    let facts = describe(b"file", &found(5, true)).unwrap();
    let pins = boundary();
    let expected = [
        ("network", hex::encode(TAIRA_NETWORK_ID_V1)),
        ("foundation_height", FOUNDATION_HEIGHT.to_string()),
        ("foundation_block", hex::encode(FOUNDATION_BLOCK)),
        ("last_archived", "22600".to_owned()),
        ("archived_block", hex::encode(pins.archived_block.as_ref())),
        ("archived_result", hex::encode([12; 32])),
        ("current_block", hex::encode(pins.current_block.as_ref())),
        ("current_result", hex::encode([14; 32])),
    ]
    .map(|(name, value)| format!("{name}={value}"));
    assert_eq!(facts.lines().take(8).collect::<Vec<_>>(), expected);
    // A client release takes over this one value, and decodes the same boundary from it.
    let frame = facts
        .lines()
        .find_map(|line| line.strip_prefix("boundary_norito="))
        .unwrap();
    let frame = hex::decode(frame).unwrap();
    let taken: TairaEncodingBoundaryV1 =
        norito::decode_canonical_with_limits(&frame, norito::canonical_decode_limits(frame.len()))
            .unwrap();
    assert_eq!(taken, pins);
    assert_eq!(
        facts
            .lines()
            .filter(|line| line.starts_with("validator="))
            .count(),
        4
    );
}

#[test]
fn only_a_checkpoint_of_the_original_network_is_read() {
    let ordinary =
        include_bytes!("../../../../../fixtures/sumeragi/native-finality/height-2-checkpoint.nrt");
    let error = TairaCheckpointSummaryV1::read(ordinary, &boundary()).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("only a checkpoint of the original"),
        "{error}"
    );
    assert!(TairaCheckpointSummaryV1::read(b"no checkpoint", &boundary()).is_err());
}

#[test]
fn a_missing_empty_or_oversized_file_is_refused() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("input");
    assert!(read(&path, 4).is_err());
    for (bytes, accepted) in [(&b""[..], false), (b"1234", true), (b"12345", false)] {
        std::fs::write(&path, bytes).unwrap();
        assert_eq!(read(&path, 4).is_ok(), accepted);
    }
}
