//! Synthetic proposals. The expected names come from the types of the data model and from the
//! encoder that the converter uses, so both sides of the comparison are separate code.
use super::*;
use iroha_core::smartcontracts::isi::multisig::taira_reservation_rows;
use iroha_crypto::{HashOf, KeyPair};
use iroha_data_model::{
    NetworkId,
    account::{AccountController, MultisigMember, MultisigPolicy},
};

#[derive(norito::Encode)]
struct Nonce([u8; 32]);

#[derive(norito::Encode)]
struct Occurrence<T> {
    domain: String,
    network_id: NetworkId,
    account: T,
    nonce: Nonce,
}

fn native<T: norito::codec::Encode>(account: T, nonce: u8) -> Hash {
    let genesis = HashOf::from_untyped_unchecked(Hash::prehashed(TAIRA_NETWORK_ID_V1));
    HashOf::try_new(&Occurrence {
        domain: "iroha.multisig.proposal-occurrence.v1".to_owned(),
        network_id: NetworkId::from_genesis_hash(genesis),
        account,
        nonce: Nonce([nonce; 32]),
    })
    .map(Hash::from)
    .unwrap()
}

fn controller(seed: u8) -> AccountController {
    with_quorum(seed, 2)
}

fn with_quorum(seed: u8, quorum: u16) -> AccountController {
    let member = |seed: u8, weight| {
        let key = KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519);
        MultisigMember::new(key.public_key().clone(), weight).unwrap()
    };
    let members = vec![member(seed, 1), member(seed + 1, 2)];
    AccountController::multisig(MultisigPolicy::new(quorum, members).unwrap())
}

fn old(kind: &str, parts: &[&[u8]]) -> Vec<u8> {
    frame(&format!("{OLD_TYPES}{kind}"), &record(parts))
}

/// The list of approvals with one member in it.
fn approved_by(seed: u8) -> Vec<u8> {
    let key = KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519);
    let member = AccountController::single(key.public_key().clone());
    let member = norito::codec::encode_adaptive(&member);
    [&1_u64.to_le_bytes()[..], &record(&[&member])].concat()
}

/// Every synthetic proposal began at this time and could stay open for 240 seconds.
const PROPOSED: u64 = 1_766_000_000_000;
const DEADLINE: u64 = PROPOSED + 240_000;

/// How the finished proposals of an example ended. The old release can write each of these.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum End {
    /// The last approval ran it.
    #[default]
    Ran,
    /// A direct cancellation, an invalidation or a recovery closed it before its deadline.
    Canceled,
    /// An invalidation or a recovery closed it at its deadline or later.
    Expired,
    /// An approval came at its deadline or later. It closed the proposal and did not run it.
    ExpiredByApproval,
}

impl End {
    /// The recorded status: 0 ran, 1 canceled, 2 expired.
    const fn status(self) -> u32 {
        match self {
            Self::Ran => 0,
            Self::Canceled => 1,
            Self::Expired | Self::ExpiredByApproval => 2,
        }
    }

    /// The old release records "expired" only from the deadline on, and the others only before.
    const fn closed_at(self) -> u64 {
        match self {
            Self::Ran | Self::Canceled => DEADLINE - 1,
            Self::Expired | Self::ExpiredByApproval => DEADLINE,
        }
    }

    /// Only an approval that closes a proposal leaves an outcome: 0 executed, 1 not executed.
    const fn outcome(self) -> Option<u32> {
        match self {
            Self::Ran => Some(0),
            Self::ExpiredByApproval => Some(1),
            Self::Canceled | Self::Expired => None,
        }
    }
}

const OUTCOME: &str = "multisig/approval-outcome/";

#[derive(Default)]
struct Example {
    rows: Rows,
    slots: BTreeMap<Hash, (Hash, Hash)>,
    end: End,
    /// Another deadline than [`DEADLINE`]. The old release sets no upper limit.
    deadline: Option<u64>,
}

impl Example {
    fn ended(end: End) -> Self {
        Self {
            end,
            ..Self::default()
        }
    }

    /// Add one proposal with the rows that the old release writes. An open one has one row. A
    /// finished one has two, and the approval that closed it leaves a third.
    ///
    /// The fields, their order and their lengths are those of the captured State. Only the
    /// instructions are no real ones: this reader takes their hash and does not open them.
    fn add(&mut self, seed: u8, nonce: u8, finished: bool) -> String {
        let controller = controller(seed);
        let owner = norito::codec::encode_adaptive(&controller);
        let mapped = native(controller.account_id().unwrap(), nonce);
        let original = native(controller, nonce);
        // Long enough for a length of two bytes.
        let body = vec![nonce; 200];
        let instructions = Hash::new(&body);
        self.slots.insert(original, (mapped, instructions));
        let [original, instructions, account, entry] = [
            original,
            instructions,
            Hash::new(&owner),
            Hash::new([seed, nonce]),
        ]
        .map(<[u8; 32]>::from);
        let [name, account, receipt] = [original, account, entry].map(hex::encode);
        let nonce = record(&[&[nonce; 32]]);
        let id = record(&[&original]);
        // No own time limit, and the two times.
        let ttl = [0_u8];
        let deadline = self.deadline.unwrap_or(DEADLINE);
        let [proposed, expires] = [PROPOSED, deadline].map(u64::to_le_bytes);
        // The second member alone reaches the quorum, the first one does not.
        let approvals = approved_by(seed + u8::from(finished && self.end == End::Ran));
        if !finished {
            self.rows.insert(
                format!("multisig/proposal/{account}/{name}"),
                old(
                    "MultisigProposalState",
                    &[
                        &TAIRA_NETWORK_ID_V1,
                        &owner,
                        &nonce,
                        &id,
                        &instructions,
                        &ttl,
                        &body,
                        &proposed,
                        &expires,
                        &approvals,
                    ],
                ),
            );
            return name;
        }
        let value = record(&[
            &TAIRA_NETWORK_ID_V1,
            &nonce,
            &id,
            &ttl,
            &body,
            &proposed,
            &expires,
            &approvals,
        ]);
        let status = self.end.status().to_le_bytes();
        let closed = self.end.closed_at().to_le_bytes();
        let height = 5_000_u64.to_le_bytes();
        let terminal: [&[u8]; 6] = [&owner, &id, &instructions, &value, &status, &closed];
        self.rows.insert(
            format!("multisig/proposal-terminal/{account}/{name}"),
            old("MultisigProposalTerminalState", &terminal),
        );
        self.rows.insert(
            format!("multisig/proposal-terminal-execution/{receipt}/{account}/{name}"),
            old(
                "MultisigProposalTerminalExecutionStateV1",
                &[&record(&terminal), &owner, &height, &entry],
            ),
        );
        if let Some(outcome) = self.end.outcome() {
            let outcome = outcome.to_le_bytes();
            self.rows.insert(
                format!("{OUTCOME}{receipt}/{account}/{name}"),
                old(
                    "MultisigApprovalOutcomeV1",
                    &[
                        &owner,
                        &owner,
                        &id,
                        &instructions,
                        &outcome,
                        &height,
                        &entry,
                    ],
                ),
            );
        }
        name
    }

    /// The table as the converter writes it into the new State.
    fn converted(&self) -> Rows {
        taira_reservation_rows(&self.slots)
            .unwrap()
            .into_iter()
            .map(|(path, row)| (path.to_string(), row))
            .collect()
    }
}

fn example() -> Example {
    let mut example = Example::default();
    example.add(1, 10, true);
    example.add(1, 11, true);
    example.add(3, 10, false);
    // Rows that name no proposal, and rows of other owners.
    for path in [
        "multisig/account/a",
        "multisig/signatory/a/b",
        "sc/multisig/proposal/a",
    ] {
        example.rows.insert(path.to_owned(), vec![1]);
    }
    example
}

fn storage(rows: &Rows) -> String {
    let rows = norito::json::to_json(rows).unwrap();
    format!(r#"{{"revert":{{}},"blocks":{rows}}}"#)
}

#[test]
fn both_readers_reserve_the_same_names_byte_for_byte() {
    let example = example();
    let mut converted = example.converted();
    assert_eq!(converted.len(), 6);
    assert_eq!(rows(&derive(&example.rows).unwrap()), converted);
    // Other rows of the new State do not disturb the comparison.
    converted.insert("sc/other".to_owned(), vec![2]);
    let table = verify(&example.rows, &converted).unwrap();
    assert_eq!(table.count, 3);
    // Both States store the rows as one table with its undo rows.
    let source = current(&storage(&example.rows)).unwrap();
    assert_eq!(verify(&source, &converted).unwrap(), table);
    assert!(current("{}").is_err());
}

/// One reserved row in its published layout, written by this file alone.
#[derive(norito::Encode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::multisig::OccurrenceReservationV1")]
struct Reserved {
    original: Hash,
    mapped: Hash,
    instructions: Hash,
}

/// Decision of the owner, 25 December 2026, questions 22, 23 and 28: "Expired, changed-signer
/// and directly cancelled proposals are carried and reserved."
///
/// Each case has the rows that the old release leaves. The expected rows and their digest come
/// from typed records in this file, not from a reader or writer of the two derivations.
#[test]
fn a_closed_proposal_is_reserved_however_it_ended_and_whoever_owns_the_account_now() {
    // The account of the proposal is `controller(1)`. The second value is the policy that the
    // old State registers now: none after a recovery to a single key.
    for (how, end, registered) in [
        (
            "an approval came too late",
            End::ExpiredByApproval,
            Some(controller(1)),
        ),
        (
            "an invalidation came after the deadline",
            End::Expired,
            Some(controller(1)),
        ),
        (
            "it ran, then the signers changed",
            End::Ran,
            Some(controller(7)),
        ),
        (
            "it ran, then the quorum changed",
            End::Ran,
            Some(with_quorum(1, 3)),
        ),
        ("it ran, then a recovery to one key", End::Ran, None),
        (
            "the account canceled it directly",
            End::Canceled,
            Some(controller(1)),
        ),
        ("a recovery canceled it", End::Canceled, None),
    ] {
        let mut example = Example::ended(end);
        example.add(1, 10, true);
        let outcomes = example.rows.keys().filter(|path| path.starts_with(OUTCOME));
        let left = usize::from(matches!(end, End::Ran | End::ExpiredByApproval));
        assert_eq!(outcomes.count(), left, "{how}");
        assert_eq!(example.rows.len(), 2 + left, "{how}");
        if let Some(now) = &registered {
            let owner = Hash::new(norito::codec::encode_adaptive(now));
            let path = format!("multisig/account/{owner}");
            example.rows.insert(path, vec![1]);
        }
        // Both names come from the policy inside the closed record, not from the present one.
        let original = native(controller(1), 10);
        let mapped = native(controller(1).account_id().unwrap(), 10);
        let instructions = Hash::new([10; 200]);
        let row = norito::encode_canonical(&Reserved {
            original,
            mapped,
            instructions,
        })
        .unwrap();
        let path = |name: Hash| format!("multisig/reservation/{}", hex::encode(name.as_ref()));
        let expected = Rows::from([(path(original), row.clone()), (path(mapped), row)]);
        assert_eq!(rows(&derive(&example.rows).unwrap()), expected, "{how}");
        // The outcome names no proposal of its own. The converter alone compares it.
        let mut without = example.rows.clone();
        without.retain(|path, _| !path.starts_with(OUTCOME));
        assert_eq!(rows(&derive(&without).unwrap()), expected, "{how}");
        let table = verify(&example.rows, &expected).unwrap();
        let mut digest = b"iroha:taira:multisig-reservations:v1\0".to_vec();
        for hash in [original, mapped, instructions] {
            digest.extend_from_slice(hash.as_ref());
        }
        assert_eq!(table.count, 1, "{how}");
        assert_eq!(table.sha256, <[u8; 32]>::from(Sha256::digest(&digest)));
        // The writer of the converter gives the same bytes.
        assert_eq!(example.converted(), expected, "{how}");
        // A State that forgot this proposal is refused.
        let refused = verify(&example.rows, &Rows::new()).unwrap_err().to_string();
        assert!(refused.contains("reserve different names"), "{refused}");
        // An account with another policy keeps its own names free.
        if let Some(now) = registered.filter(|now| *now != controller(1)) {
            let free = [native(now.account_id().unwrap(), 10), native(now, 10)];
            assert!(free.iter().all(|name| !expected.contains_key(&path(*name))));
        }
    }
}

/// The ways to end differ in the source, and nowhere in the table.
#[test]
fn the_status_of_a_closed_proposal_changes_no_reservation() {
    let ends = [
        End::Ran,
        End::Canceled,
        End::Expired,
        End::ExpiredByApproval,
    ];
    let [ran, canceled, expired, late] = ends.map(|end| {
        let mut example = Example::ended(end);
        example.add(1, 10, true);
        example.add(3, 11, true);
        let converted = example.converted();
        let table = verify(&example.rows, &converted).unwrap();
        assert_eq!(table.count, 2);
        (example.rows, converted, table)
    });
    for other in [&canceled, &expired, &late] {
        assert_ne!(ran.0, other.0);
        assert_eq!((&ran.1, &ran.2), (&other.1, &other.2));
    }
    assert_ne!(canceled.0, expired.0);
    // Both are recorded as expired. The late approval also left its outcome.
    let mut without = late.0;
    without.retain(|path, _| !path.starts_with(OUTCOME));
    assert_eq!(without, expired.0);
}

/// Ruling 61. An open proposal ends with the cut, even if it could stay open for years. Both of
/// its names are reserved, so nobody can bring it up again.
#[test]
fn an_open_proposal_is_reserved_whatever_its_deadline() {
    const YEAR: u64 = 365 * 86_400_000;
    let tables = [DEADLINE, PROPOSED + 10 * YEAR, u64::MAX].map(|deadline| {
        let mut example = Example {
            deadline: Some(deadline),
            ..Example::default()
        };
        example.add(1, 10, false);
        example.add(3, 11, false);
        let converted = example.converted();
        assert_eq!(converted.len(), 4);
        let table = verify(&example.rows, &converted).unwrap();
        assert_eq!(table.count, 2);
        // A converter that drops an open proposal is refused.
        let mut dropped = Example::default();
        dropped.add(1, 10, false);
        let said = verify(&example.rows, &dropped.converted()).unwrap_err();
        assert!(
            said.to_string().contains("reserve different names"),
            "{said}"
        );
        (example.rows, converted, table)
    });
    let [passed, far, never] = &tables;
    assert_ne!(passed.0, far.0);
    assert_ne!(far.0, never.0);
    for other in [far, never] {
        assert_eq!((&passed.1, &passed.2), (&other.1, &other.2));
    }
}

#[test]
fn one_changed_source_row_changes_the_table() {
    let example = example();
    let converted = example.converted();
    let own = derive(&example.rows).unwrap();
    // Another valid proposal in the place of one.
    let mut other = Example::default();
    other.add(1, 10, true);
    other.add(1, 11, true);
    other.add(3, 12, false);
    let changed = derive(&other.rows).unwrap();
    assert_eq!(changed.len(), own.len());
    assert_ne!(measure(&changed).unwrap(), measure(&own).unwrap());
    let refused = |rows: &Rows| verify(rows, &converted).unwrap_err().to_string();
    assert!(refused(&other.rows).contains("reserve different names"));
    // One proposal less, and one more.
    let mut fewer = example.rows.clone();
    fewer.retain(|path, _| !path.starts_with("multisig/proposal/"));
    assert!(refused(&fewer).contains("reserve different names"));
    let mut more = self::example();
    more.add(5, 10, true);
    assert!(refused(&more.rows).contains("reserve different names"));
    // A single changed byte in any proposal row is refused before a comparison.
    for (path, row) in &example.rows {
        if !path.starts_with("multisig/proposal") {
            continue;
        }
        for at in [0, 6, 23, 31, 39, HEADER + 1, row.len() - 1] {
            let mut rows = example.rows.clone();
            rows.get_mut(path).unwrap()[at] ^= 1;
            assert!(derive(&rows).is_err(), "{path} {at}");
        }
    }
}

#[test]
fn a_table_with_any_other_row_is_refused() {
    let example = example();
    let good = example.converted();
    verify(&example.rows, &good).unwrap();
    let first = good.keys().next().unwrap().clone();
    let refused = |change: &dyn Fn(&mut Rows)| {
        let mut rows = good.clone();
        change(&mut rows);
        assert!(verify(&example.rows, &rows).is_err());
    };
    refused(&Rows::clear);
    refused(&|rows| drop(rows.remove(&first)));
    refused(&|rows| *rows.get_mut(&first).unwrap().last_mut().unwrap() ^= 1);
    refused(&|rows| drop(rows.insert(TABLE.to_owned(), vec![1])));
    refused(&|rows| {
        let row = rows[&first].clone();
        rows.insert(format!("{TABLE}/{}", "01".repeat(32)), row);
    });
}

#[test]
fn an_incomplete_or_unknown_multisig_record_is_refused() {
    let refused = |change: &dyn Fn(&mut Rows), reason: &str| {
        let mut rows = example().rows;
        change(&mut rows);
        let error = derive(&rows).unwrap_err().to_string();
        assert!(error.contains(reason), "{error}");
    };
    let drop_one = |rows: &mut Rows, kind: &str| {
        let path = rows.keys().find(|path| path.starts_with(kind)).unwrap();
        let path = path.clone();
        rows.remove(&path).unwrap()
    };
    let without = "no record of its execution";
    refused(
        &|rows| drop(drop_one(rows, "multisig/proposal-terminal-execution/")),
        without,
    );
    refused(
        &|rows| drop(drop_one(rows, "multisig/proposal-terminal/")),
        without,
    );
    for path in ["multisig", "multisig/reservation/x", "multisig/new/x"] {
        refused(
            &|rows| drop(rows.insert(path.to_owned(), vec![1])),
            "unknown multisig row",
        );
    }
    // The path must end with the name that the content gives.
    refused(
        &|rows| {
            let row = drop_one(rows, "multisig/proposal/");
            rows.insert(format!("multisig/proposal/a/{}", "01".repeat(32)), row);
        },
        "does not match its own name",
    );
    // The same proposal cannot stand at two places.
    refused(
        &|rows| {
            let row = drop_one(rows, "multisig/proposal/");
            let name = example().add(3, 10, false);
            for owner in ["a", "b"] {
                rows.insert(format!("multisig/proposal/{owner}/{name}"), row.clone());
            }
        },
        "share a name",
    );
}

#[test]
fn a_length_has_one_spelling_and_a_record_no_rest() {
    let long = [7; 300];
    assert_eq!(split(&record(&[b"a", &long])).unwrap(), [&b"a"[..], &long]);
    for bad in [
        &[5, 1][..],
        &[0x80],
        &[0x81, 0],
        &[0x80, 0x80, 0x80, 0x80, 0x80, 1],
    ] {
        assert!(split(bad).is_err(), "{bad:?}");
    }
    assert!(exactly::<1>(&record(&[b"a", b"b"])).is_err());
    assert!(list(&[2, 0, 0, 0, 0, 0, 0, 0, 1, 9]).is_err());
    assert_eq!(list(&[1, 0, 0, 0, 0, 0, 0, 0, 1, 9]).unwrap(), [&[9][..]]);
}

/// The fixed example that the owner of the table publishes.
#[test]
fn the_published_example_has_exactly_these_bytes() {
    let names = Names::from([([1; 32], ([3; 32], [5; 32]))]);
    let hashes = [1_u8, 3, 5].map(|byte| format!("20{}", hex::encode([byte; 32])));
    let row = format!(
        "4e52543000003e4d7945161f75c334a9470d74da6df1006300000000000000a347ca7504f35ad602{}",
        hashes.concat()
    );
    let rows = rows(&names);
    assert_eq!(rows.len(), 2);
    for (path, bytes) in rows {
        assert!(path == format!("{TABLE}/{}", "01".repeat(32)) || path.ends_with(&"03".repeat(32)));
        assert_eq!(hex::encode(bytes), row);
    }
    let table = measure(&names).unwrap();
    assert_eq!(table.count, 1);
    assert_eq!(
        hex::encode(table.sha256),
        "f9b22c2d69c7a6d11e75c88d207879d7c3145206f5379a6befb5ba847cc176b3"
    );
}

/// The captured State of the original network. `TAIRA_REAL_STATE` is the folder with one file
/// for each member of the State.
#[test]
#[ignore = "needs TAIRA_REAL_STATE"]
fn the_captured_state_reserves_the_known_87_names() {
    let folder = std::env::var("TAIRA_REAL_STATE").expect("set TAIRA_REAL_STATE");
    let path = std::path::Path::new(&folder).join("world.smart_contract_state.json");
    let source = std::fs::read_to_string(path).unwrap();
    let names = derive(&current(&source).unwrap()).unwrap();
    let table = measure(&names).unwrap();
    assert_eq!(table.count, 87);
    assert_eq!(
        hex::encode(table.sha256),
        "1c902f6479790bdfaf556de7013676f82d94aa1b2dd78ba1d92a89315ba74bde"
    );
    let slots = names
        .iter()
        .map(|(original, (mapped, instructions))| {
            let [original, mapped, instructions] =
                [original, mapped, instructions].map(|hash| Hash::prehashed(*hash));
            (original, (mapped, instructions))
        })
        .collect();
    let native: Rows = taira_reservation_rows(&slots)
        .unwrap()
        .into_iter()
        .map(|(path, row)| (path.to_string(), row))
        .collect();
    assert_eq!(rows(&names), native);
}
