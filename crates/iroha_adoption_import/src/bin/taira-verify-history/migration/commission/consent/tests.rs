//! Synthetic authors, contracts and cuts. None of these keys belongs to a Taira account.
use super::super::{
    archived::{ROWS, tests::unread},
    lists::{Kept, Row as Listed},
    tests::example as commission_example,
};
use super::*;
use iroha_crypto::{HashOf, KeyPair};
use iroha_data_model::{
    NetworkId,
    account::AccountId,
    block::BlockHeader,
    events::{
        EventFilterBox,
        time::{ExecutionTime, TimeEventFilter},
    },
    smart_contract::manifest::{TriggerCallback, TriggerDescriptor},
    trigger::action::Repeats,
};
use iroha_model_base::{metadata::Metadata, topology::DataSpaceId};

const FIRST: u64 = 6_000;
const LAST: u64 = 6_100;
/// The height of the commissioning example. It lies inside the window.
const CUT: u64 = 6_001;
const TIME: u64 = 1_800_000_000_000;
const UNTIL: u64 = TIME + 86_400_000;

fn author(seed: u8) -> KeyPair {
    KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519)
}

/// Synthetic program. Even numbers have the longer header that no longer executes.
pub(in super::super) fn program(byte: u8) -> Vec<u8> {
    let mut code = vec![byte; 80];
    let header = if byte % 2 == 0 { 49 } else { 48 };
    code[header..header + 4].copy_from_slice(b"CNTR");
    code
}

fn code(byte: u8) -> Hash {
    contract_code_hash(&program(byte))
}

pub(in super::super) fn address(nonce: u64) -> ContractAddress {
    let network = NetworkId::from_genesis_hash(HashOf::<BlockHeader>::from_untyped_unchecked(
        Hash::new(b"synthetic consent network"),
    ));
    let deployer = AccountId::new(author(61).public_key().clone());
    ContractAddress::derive(&network, &deployer, nonce, DataSpaceId::UNIVERSAL).unwrap()
}

/// One lifecycle row of the source.
#[derive(Clone)]
pub(in super::super) struct Row {
    nonce: u64,
    active: Option<u8>,
    retained: Option<u8>,
    revision: u64,
    owner: &'static str,
}

pub(in super::super) fn row(nonce: u64, held: u8) -> Row {
    Row {
        nonce,
        active: Some(held),
        retained: Some(held),
        revision: 1,
        owner: r#"{"owner":"Account","value":"synthetic"}"#,
    }
}

/// Rows of one table that is keyed by artifact.
pub(in super::super) fn table(rows: impl IntoIterator<Item = (u8, String)>) -> String {
    let rows: Vec<_> = rows
        .into_iter()
        .map(|(byte, row)| format!("{}:{row}", artifact_key(byte)))
        .collect();
    format!(r#"{{"revert":{{}},"blocks":{{{}}}}}"#, rows.join(","))
}

/// The exact manifest row of one stored program. Originals 11 and 12 share an author.
/// Program 15 names no author, and the author of program 17 has a validator key.
fn manifest_row(byte: u8) -> String {
    let signer = match byte {
        13 => author(62),
        17 => KeyPair::from_seed(vec![61; 32], Algorithm::BlsNormal),
        _ => author(61),
    };
    let signer = signer.public_key();
    if byte == 15 {
        return format!(r#"{{"manifest":{byte},"provenance":null}}"#);
    }
    format!(r#"{{"manifest":{byte},"provenance":{{"signer":"{signer}","signature":"00"}}}}"#)
}

/// Identity of an original: the digest of its manifest row.
fn id(byte: u8) -> [u8; 32] {
    sha(manifest_row(byte).as_bytes())
}

/// A source that stores programs 11, 12 and 13, and every other program in use.
pub(in super::super) fn source(rows: &[Row]) -> String {
    let hash = |held: Option<u8>| json::to_json(&held.map(code)).unwrap();
    let mut stored = BTreeSet::from([11, 12, 13]);
    stored.extend(rows.iter().filter_map(|row| row.active.or(row.retained)));
    let codes = table(
        stored
            .iter()
            .map(|byte| (*byte, json::to_json(&program(*byte)).unwrap())),
    );
    let manifests = table(stored.iter().map(|byte| (*byte, manifest_row(*byte))));
    let instances: Vec<_> = rows
        .iter()
        .filter(|row| row.active.is_some())
        .map(|row| format!(r#""{}":{}"#, address(row.nonce), hash(row.active)))
        .collect();
    let instances = instances.join(",");
    let rows: Vec<_> = rows
        .iter()
        .map(|r| {
            format!(
                r#""{}":{{"subject":"synthetic","lifecycle":{{"owner":{},"active_code_hash":{},"retained_code_hash":{},"revision":{}}}}}"#,
                address(r.nonce),
                r.owner,
                hash(r.active),
                hash(r.retained),
                r.revision
            )
        })
        .collect();
    format!(
        r#"{{"native_execution_tip":{{"blocks":{{"creation_time_ms":{TIME}}}}},"world":{{"contract_code":{codes},"contract_manifests":{manifests},"contract_instances":{{"revert":{{}},"blocks":{{{instances}}}}},"contract_subject_bindings":{{"revert":{{}},"blocks":{{{}}}}}}}}}"#,
        rows.join(",")
    )
}

/// The same source with one more program that has no manifest.
pub(in super::super) fn unpublished(source: &str, byte: u8) -> String {
    let start = r#""contract_code":{"revert":{},"blocks":{"#;
    assert_eq!(source.matches(start).count(), 1);
    let row = json::to_json(&program(byte)).unwrap();
    source.replacen(start, &format!("{start}{}:{row},", artifact_key(byte)), 1)
}

/// The same source with 1,100 more programs that have no manifest.
pub(in super::super) fn flooded(source: &str) -> String {
    let start = r#""contract_code":{"revert":{},"blocks":{"#;
    assert_eq!(source.matches(start).count(), 1);
    let row = |number: u32| {
        let code = number.to_le_bytes().to_vec();
        let mut key = String::new();
        ContractArtifactId::new(DataSpaceId::UNIVERSAL, contract_code_hash(&code))
            .encode_json_key(&mut key);
        format!("{key}:{},", json::to_json(&code).unwrap())
    };
    let rows: Vec<_> = (0..1_100).map(row).collect();
    source.replacen(start, &format!("{start}{}", rows.concat()), 1)
}

fn artifact_key(byte: u8) -> String {
    let mut key = String::new();
    ContractArtifactId::new(DataSpaceId::UNIVERSAL, code(byte)).encode_json_key(&mut key);
    key
}

/// A program that the current compiler made.
pub(in super::super) const CURRENT: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../kotodama_lang/src/samples/asset_ops.to"
));

/// A synthetic supplied image with a real manifest shape. Outside tests, `Image::admit`
/// is the only way to get one.
pub(in super::super) fn image(byte: u8) -> Image {
    let mut manifest = Image::admit(CURRENT.to_vec()).unwrap().manifest;
    manifest.code_hash = Some(code(byte));
    Image {
        code: program(byte),
        manifest,
    }
}

/// The three bound contracts of the originals.
pub(in super::super) fn bound() -> [Row; 3] {
    [row(1, 11), row(2, 12), row(3, 13)]
}

/// Everything that one seat derives for itself.
pub(in super::super) struct Seat {
    pub(in super::super) donor: Cut,
    release: Vec<u8>,
    pub(in super::super) contracts: Contracts,
    pub(in super::super) supplied: Supplied,
}

impl Seat {
    /// The author of 11 and 12 supplies image 21 for both. The author of 13 supplies 23.
    pub(in super::super) fn new() -> Self {
        Self {
            donor: commission_example().0.source,
            release: release::example(1, 2, 5),
            contracts: contracts(&source(&bound())).unwrap(),
            supplied: [(11, 21), (12, 21), (13, 23)]
                .map(|(original, new)| (id(original), image(new)))
                .into(),
        }
    }

    /// The author of 11 supplies a program that admission accepts. Nobody else supplies one.
    pub(in super::super) fn current() -> Self {
        Self {
            supplied: [(id(11), Image::admit(CURRENT.to_vec()).unwrap())].into(),
            ..Self::new()
        }
    }

    /// The image for original 13 declares a trigger that runs as this account.
    pub(in super::super) fn with_trigger_of(mut self, account: AccountId) -> Self {
        let image = self.supplied.get_mut(&id(13)).unwrap();
        let entry = &mut image.manifest.entrypoints.as_mut().unwrap()[0];
        let entrypoint = entry.name.clone();
        entry.triggers.push(TriggerDescriptor {
            id: "watch".parse().unwrap(),
            repeats: Repeats::Indefinitely,
            filter: EventFilterBox::Time(TimeEventFilter(ExecutionTime::PreCommit)),
            authority: Some(account),
            metadata: Metadata::default(),
            callback: TriggerCallback {
                namespace: None,
                entrypoint,
            },
        });
        self
    }

    pub(in super::super) fn local(&self) -> Local<'_> {
        Local {
            donor: &self.donor,
            release: &self.release,
            contracts: &self.contracts,
            supplied: &self.supplied,
        }
    }

    /// Sign the consents to originals 11, 12 and 13 with these keys.
    fn sign(&self, window: Window, seeds: [u8; 3]) -> Vec<Signed> {
        prepared(&self.local(), window)
            .unwrap()
            .into_iter()
            .map(|Prepared { consent, manifest }| {
                let index = [11, 12, 13]
                    .iter()
                    .position(|b| id(*b) == consent.original());
                let key = author(seeds[index.unwrap()]);
                Signed {
                    signature: Signature::new(key.private_key(), &frame(&consent).unwrap()),
                    manifest_signature: Signature::new(key.private_key(), &manifest),
                    consent,
                }
            })
            .collect()
    }

    /// Every author's consent, except for the listed originals.
    pub(in super::super) fn record_without(&self, absent: &[u8]) -> Vec<u8> {
        let mut signed = self.sign(window(), [61, 61, 62]);
        signed.retain(|given| !absent.iter().any(|b| id(*b) == given.consent.original()));
        record(&signed)
    }

    /// The originals whose consent verified, and what was refused.
    fn outcome(&self, record: &[u8]) -> (Vec<u8>, String) {
        let (valid, ignored) = verified(&self.local(), record).unwrap();
        let artifact = |byte| ContractArtifactId::new(DataSpaceId::UNIVERSAL, code(byte));
        let valid = [11, 12, 13]
            .into_iter()
            .filter(|byte| valid.contains_key(&artifact(*byte)))
            .collect();
        (valid, ignored.join("\n"))
    }
}

/// The given consent for one original.
fn of(signed: &mut [Signed], byte: u8) -> &mut Signed {
    let mut rows = signed.iter_mut();
    rows.find(|given| given.consent.original() == id(byte))
        .unwrap()
}

fn record(signed: &Vec<Signed>) -> Vec<u8> {
    norito::encode_canonical(signed).unwrap()
}

fn window() -> Window {
    Window::new(FIRST, LAST, TIME, UNTIL).unwrap()
}

fn void_line(original: u8) -> String {
    format!("VOID original={}", hex::encode(id(original)))
}

#[test]
fn every_consent_needs_its_own_author_and_original() {
    let seat = Seat::new();
    let good = seat.sign(window(), [61, 61, 62]);
    assert_eq!(
        seat.outcome(&record(&good)),
        (vec![11, 12, 13], String::new())
    );

    // Another author, including the author of a different original, voids only that one.
    for (seeds, valid) in [
        ([61, 61, 61], vec![11, 12]),
        ([63, 63, 62], vec![13]),
        ([61, 61, 63], vec![11, 12]),
    ] {
        let (found, ignored) = seat.outcome(&record(&seat.sign(window(), seeds)));
        assert_eq!(found, valid);
        assert!(ignored.contains("invalid signature"), "{ignored}");
        assert!(ignored.contains("invalid manifest signature"), "{ignored}");
    }
    // The convergent pair has one author and one image, yet neither consent serves both.
    let mut swapped = good.clone();
    of(&mut swapped, 12).signature = of(&mut good.clone(), 11).signature.clone();
    assert_eq!(seat.outcome(&record(&swapped)).0, [11, 13]);
    // Each of the two signatures is required in its own place.
    let mut swapped = good.clone();
    let given = of(&mut swapped, 13);
    std::mem::swap(&mut given.signature, &mut given.manifest_signature);
    assert_eq!(seat.outcome(&record(&swapped)).0, [11, 12]);

    // Absent authors are no error. They only leave their own originals out.
    assert_eq!(seat.outcome(&seat.record_without(&[13])).0, [11, 12]);
    assert_eq!(
        seat.outcome(&record(&Vec::new())),
        (Vec::new(), String::new())
    );

    let refuse = |bytes: &[u8]| assert!(verified(&seat.local(), bytes).is_err());
    let mut repeated = good.clone();
    repeated[1] = good[0].clone();
    refuse(&record(&repeated));
    let mut reordered = good.clone();
    reordered.swap(0, 2);
    refuse(&record(&reordered));
    let mut trailing = record(&good);
    trailing.push(0);
    refuse(&trailing);
    refuse(&[]);
    // One image can keep only one manifest signature.
    let mut two = good.clone();
    of(&mut two, 12).manifest_signature = of(&mut good.clone(), 13).signature.clone();
    refuse(&record(&two));

    // The same fields without this domain are a different message.
    let mut bare = good.clone();
    let given = of(&mut bare, 11);
    let message = norito::encode_canonical(&given.consent).unwrap();
    given.signature = Signature::new(author(61).private_key(), &message);
    assert_eq!(seat.outcome(&record(&bare)).0, [12, 13]);
}

#[test]
fn a_consent_cannot_move_to_another_network_release_or_image() {
    let mut seat = Seat::new();
    let signed = record(&seat.sign(window(), [61, 61, 62]));

    // The runtime selection depends on the cut, so it is left to the validators.
    seat.release = release::example(1, 2, 9);
    assert_eq!(seat.outcome(&signed).0, [11, 12, 13]);
    // A rebuild voids every consent, and the report names each of them.
    for other in [release::example(9, 2, 5), release::example(1, 9, 5)] {
        seat.release = other;
        let (valid, ignored) = seat.outcome(&signed);
        assert!(valid.is_empty());
        assert_eq!(ignored.matches("REBUILT RELEASE").count(), 3);
        for original in [11, 12, 13] {
            assert!(ignored.contains(&void_line(original)), "{ignored}");
        }
    }
    seat.release = release::example(1, 2, 5);
    seat.donor.network[0] ^= 1;
    assert!(seat.outcome(&signed).0.is_empty());
    seat.donor.network[0] ^= 1;
    assert_eq!(seat.outcome(&signed).0, [11, 12, 13]);

    // One changed byte in an image or its manifest, or a missing file, voids that consent.
    let changes: [fn(&mut Supplied); 3] = [
        |images| images.get_mut(&id(13)).unwrap().code[79] ^= 1,
        |images| images.get_mut(&id(13)).unwrap().manifest.seiyaku_name = Some("other".into()),
        |images| drop(images.remove(&id(13))),
    ];
    for change in changes {
        let mut seat = Seat::new();
        change(&mut seat.supplied);
        let (valid, ignored) = seat.outcome(&signed);
        assert_eq!(valid, [11, 12]);
        assert!(ignored.contains(&void_line(13)), "{ignored}");
    }
    // An image without a consent is not used, and does not disturb the others.
    let mut seat = Seat::new();
    seat.supplied.insert([9; 32], image(25));
    assert_eq!(seat.outcome(&signed).0, [11, 12, 13]);
}

#[test]
fn an_image_is_accepted_only_for_a_bound_original_with_one_ed25519_author() {
    let refusal = |rows: &[Row], original: [u8; 32], new: u8| {
        let mut seat = Seat::new();
        seat.contracts = contracts(&source(rows)).unwrap();
        seat.supplied.insert(original, image(new));
        prepared(&seat.local(), window())
            .err()
            .map(|e| e.to_string())
    };
    let with = |byte| [bound().as_slice(), &[row(4, byte)]].concat();
    assert_eq!(refusal(&with(19), id(19), 25), None);
    for (rows, original, new, reason) in [
        (with(19), [9; 32], 25, "unknown original"),
        (vec![row(1, 11), row(2, 12)], id(13), 23, "no address uses"),
        (with(15), id(15), 25, "names no author"),
        (with(17), id(17), 25, "key type"),
        // An image of another author, and a program that is already stored.
        (bound().to_vec(), id(13), 21, "another program or author"),
        (bound().to_vec(), id(13), 12, "another program or author"),
    ] {
        let found = refusal(&rows, original, new).unwrap();
        assert!(found.contains(reason), "{found}");
    }
}

#[test]
fn a_changed_binding_at_the_cut_voids_only_its_own_consent() {
    let mut seat = Seat::new();
    let signed = record(&seat.sign(window(), [61, 61, 62]));

    // Later contracts of others and addresses without code do not matter here. The
    // disposition table covers them.
    let mut later = bound().to_vec();
    later.push(row(4, 44));
    later.push(Row {
        active: None,
        retained: None,
        ..row(5, 0)
    });
    seat.contracts = contracts(&source(&later)).unwrap();
    assert_eq!(seat.outcome(&signed).0, [11, 12, 13]);

    let mut owner = bound();
    owner[0].owner = r#"{"owner":"Account","value":"another"}"#;
    let mut revision = bound();
    revision[0].revision = 2;
    // Also suspended, rebound, removed, or used at a second address.
    let mut suspended = bound();
    suspended[0].active = None;
    for rows in [
        owner.to_vec(),
        revision.to_vec(),
        suspended.to_vec(),
        vec![row(1, 44), row(2, 12), row(3, 13)],
        vec![row(2, 12), row(3, 13)],
        vec![row(1, 11), row(6, 11), row(2, 12), row(3, 13)],
    ] {
        seat.contracts = contracts(&source(&rows)).unwrap();
        let (valid, ignored) = seat.outcome(&signed);
        assert_eq!(valid, [12, 13]);
        assert!(ignored.contains(&void_line(11)), "{ignored}");
    }
}

#[test]
fn a_consent_is_usable_only_inside_its_bounded_window() {
    let mut seat = Seat::new();
    assert_eq!(seat.donor.height, CUT);
    let signed = record(&seat.sign(window(), [61, 61, 62]));
    for (height, admitted) in [
        (FIRST - 1, false),
        (FIRST, true),
        (LAST, true),
        (LAST + 1, false),
    ] {
        // Another block, snapshot or state is the validators' decision, not the author's.
        seat.donor.height = height;
        seat.donor.block[0] ^= 1;
        seat.donor.snapshot_sha256[0] ^= 1;
        assert_eq!(seat.outcome(&signed).0.len() == 3, admitted, "{height}");
    }
    seat.donor.height = CUT;
    // The source block's own time bounds the consent as well.
    for (time, admitted) in [
        (TIME - 1, false),
        (TIME, true),
        (UNTIL, true),
        (UNTIL + 1, false),
    ] {
        seat.contracts.time_ms = time;
        assert_eq!(seat.outcome(&signed).0.len() == 3, admitted, "{time}");
    }
    seat.contracts.time_ms = TIME;

    // A record cannot widen its window, and an unlimited one is never accepted.
    let mut widened = seat.sign(window(), [61, 61, 62]);
    of(&mut widened, 11).consent.window.last += 1;
    let (valid, ignored) = seat.outcome(&record(&widened));
    assert_eq!(valid, [12, 13]);
    assert!(ignored.contains("invalid signature"));
    for unlimited in [
        Window {
            last: u64::MAX,
            ..window()
        },
        Window {
            until_ms: u64::MAX,
            ..window()
        },
    ] {
        let (valid, ignored) = seat.outcome(&record(&seat.sign(unlimited, [61, 61, 62])));
        assert!(valid.is_empty());
        assert!(ignored.contains("unbounded window"));
    }

    let heights = |first, last| Window::new(first, last, TIME, UNTIL).is_ok();
    assert!(!heights(0, 5));
    assert!(!heights(6, 5));
    assert!(heights(5, 5));
    assert!(heights(5, 5 + MAX_WINDOW - 1));
    assert!(!heights(5, 5 + MAX_WINDOW));
    let times = |from, until| Window::new(FIRST, LAST, from, until).is_ok();
    assert!(!times(0, 5));
    assert!(!times(6, 5));
    assert!(times(TIME, TIME + MAX_WINDOW_MS));
    assert!(!times(TIME, TIME + MAX_WINDOW_MS + 1));

    let text = |values: &[&str]| values.iter().map(|v| (*v).to_owned()).collect::<Vec<_>>();
    let parse = |values: &[&str]| Window::parse(&text(values), &seat.contracts);
    let until = UNTIL.to_string();
    assert_eq!(parse(&["6000", "6100", &until]).unwrap(), window());
    assert!(parse(&["6000", "6100"]).is_err());
    assert!(parse(&["6000", "x", &until]).is_err());
}

#[test]
fn malformed_releases_and_sources_are_refused() {
    let seat = Seat::new();
    for release in [vec![], release::example(0, 2, 5)] {
        let local = Local {
            release: &release,
            ..seat.local()
        };
        assert!(prepared(&local, window()).is_err());
    }

    let good = source(&[row(1, 11)]);
    let set = contracts(&good).unwrap();
    assert_eq!((set.bindings.len(), set.stored.len()), (1, 3));
    assert_eq!(set.time_ms, TIME);
    let executes: Vec<_> = [11, 12]
        .map(|byte| ContractArtifactId::new(DataSpaceId::UNIVERSAL, code(byte)))
        .map(|artifact| set.stored[&artifact].executes)
        .into();
    assert_eq!(executes, [true, false]);
    for broken in [
        "{}".to_owned(),
        good.replace("contract_subject_bindings", "other"),
        good.replace("contract_manifests", "other"),
        good.replace("creation_time_ms", "other"),
        good.replace("retained_code_hash", "other"),
        good.replace("contract_instances", "other"),
        good.replace("signer", "other"),
        good.replace("\"revision\":1", "\"revision\":\"x\""),
        good.replace(&address(1).to_string(), "not-an-address"),
        good.replacen("\"0|", "\"1|", 1),
        good.replace(
            &json::to_json(&program(12)).unwrap(),
            &json::to_json(&program(14)).unwrap(),
        ),
    ] {
        assert_ne!(broken, good);
        assert!(contracts(&broken).is_err());
    }
    // The two tables of active addresses must agree.
    let other = source(&[row(1, 12)]);
    let instances = |text: &str| {
        let start = text.find("\"contract_instances\"").unwrap();
        text[start..text.find(",\"contract_subject_bindings\"").unwrap()].to_owned()
    };
    assert!(contracts(&good.replace(&instances(&good), &instances(&other))).is_err());
}

/// Finding 43. Any account of the old network could store a program without a manifest, up to the
/// last block. It must not stop the cut and must not void a consent.
#[test]
fn a_program_without_a_manifest_is_left_out_and_every_other_difference_is_refused() {
    let good = source(&bound());
    let own = contracts(&good).unwrap();
    let mut seat = Seat::new();
    let signed = record(&seat.sign(window(), [61, 61, 62]));
    let other = contracts(&unpublished(&good, 44)).unwrap();
    assert_eq!(other.stored, own.stored);
    assert_eq!(other.bindings, own.bindings);
    seat.contracts = other;
    assert_eq!(seat.outcome(&signed), (vec![11, 12, 13], String::new()));

    let refused = |source: &str| contracts(source).err().unwrap().to_string();
    let without = |source: &str, row: &str| {
        assert_eq!(source.matches(row).count(), 1, "{row}");
        source.replacen(row, "", 1)
    };
    // The old release removed no program that has a manifest.
    let row = json::to_json(&program(12)).unwrap();
    let said = refused(&without(&good, &format!("{}:{row},", artifact_key(12))));
    let key = artifact_key(12);
    let expected = format!(
        "the program of the stored manifest {} is missing",
        key.trim_matches('"')
    );
    assert_eq!(said, expected);
    // The old release bound no address to a program without a manifest.
    let used = source(&[bound().as_slice(), &[self::row(4, 44)]].concat());
    contracts(&used).unwrap();
    let key = artifact_key(44);
    let bare = without(&used, &format!(",{key}:{}", manifest_row(44)));
    let said = |why| {
        let (address, code) = (address(4), code(44));
        format!("the contract {address} holds a program that {why}: {code}")
    };
    assert_eq!(refused(&bare), said("has no manifest"));
    let row = json::to_json(&program(44)).unwrap();
    let neither = without(&bare, &format!(",{key}:{row}"));
    assert_eq!(refused(&neither), said("is not stored"));
}

/// Finding 45. No number of programs or addresses that strangers store stops the validators.
#[test]
fn a_long_table_of_programs_and_addresses_is_read_completely() {
    let own = contracts(&source(&bound())).unwrap();
    let more = (4..1_100).map(|nonce| row(nonce, 11));
    let rows: Vec<_> = bound().into_iter().chain(more).collect();
    let found = contracts(&flooded(&source(&rows))).unwrap();
    assert_eq!(found.stored, own.stored);
    let held = |contracts: &Contracts| contracts.bindings.values().map(Vec::len).sum::<usize>();
    assert_eq!((held(&own), held(&found)), (3, 1_099));
}

/// Ruling 73. A stranger can write such a row in the last block. The author signs a sentence
/// without a number, so his consent holds.
#[test]
fn one_more_row_that_no_rule_can_convert_voids_no_consent() {
    let good = source(&bound());
    let world = r#""world":{"#;
    let storage = |rows: &str| {
        let table = format!(r#""smart_contract_state":{{"revert":{{}},"blocks":{{{rows}}}}}"#);
        assert_eq!(good.matches(world).count(), 1);
        good.replacen(world, &format!("{world}{table},"), 1)
    };
    let mut seat = Seat::new();
    seat.contracts = contracts(&storage("")).unwrap();
    let signed = record(&seat.sign(window(), [61, 61, 62]));
    seat.contracts = contracts(&storage(r#""sc/aa/Note":"00""#)).unwrap();
    assert_eq!(seat.outcome(&signed), (vec![11, 12, 13], String::new()));
    assert_eq!(record(&seat.sign(window(), [61, 61, 62])), signed);
}

/// The request to the author of original 11: the name of its files, both messages that he signs,
/// and the page.
pub(in super::super) fn request_example() -> (String, [Vec<u8>; 2], String) {
    let requests = prepared(&Seat::new().local(), window()).unwrap();
    let mut requests = requests.into_iter();
    let found = requests.find(|request| request.consent.original() == id(11));
    let Prepared { consent, manifest } = found.unwrap();
    let message = frame(&consent).unwrap();
    let text = explain(&consent, &message).unwrap();
    (hex::encode(consent.original()), [message, manifest], text)
}

#[test]
fn a_request_explains_itself_in_plain_words() {
    let seat = Seat::new();
    let mut texts = BTreeMap::new();
    for Prepared { consent, manifest } in prepared(&seat.local(), window()).unwrap() {
        let message = frame(&consent).unwrap();
        let text = explain(&consent, &message).unwrap();
        for value in [
            hex::encode(sha(&message)),
            hex::encode(sha(&manifest)),
            hex::encode(consent.replacement.sha256),
            consent.author.to_string(),
            consent.source.code_hash.to_string(),
            consent.replacement.target.code_hash.to_string(),
            consent.bindings[0].address.clone(),
        ] {
            assert!(text.contains(&value), "{value}");
        }
        let head = format!(
            "taira-page:v1 purpose=author network={} request={}\nREQUEST TO THE AUTHOR",
            hex::encode(consent.network),
            hex::encode(sha(&message))
        );
        assert!(text.starts_with(&head), "{text}");
        // The limits belong to the first signature only. The author must not believe that the
        // second one ends with this upgrade.
        let (first, second) = text.split_once("\nThe second signature, for ").unwrap();
        let limits = first.split_once(".bin, is valid only for:\n").unwrap().1;
        assert!(limits.starts_with("  network            "), "{limits}");
        assert!(second.contains("names no network and no date"));
        assert!(second.contains("wherever exactly\nthis program is deployed"));
        assert!(!text.contains("The signature is valid only for"));
        assert!(text.contains("The image that you supplied: 80 bytes"));
        assert!(text.contains("cannot be used after the upgrade"));
        // Ruling 73. The script that shows the page to the author has the same two lines.
        assert!(text.contains(
            "\n  Rows of your contract that no rule can convert go on byte for byte, under the old \
             account names.\n  The list names them.\n"
        ));
        texts.insert(consent.original(), text);
    }
    assert!(texts[&id(11)].contains("without your signature it stops working"));
    assert!(texts[&id(12)].contains("already refuses every call"));

    assert_eq!(utc(0), "1970-01-01 00:00:00 UTC");
    assert_eq!(utc(951_782_400_000), "2000-02-29 00:00:00 UTC");
    assert_eq!(utc(1_798_761_599_000), "2026-12-31 23:59:59 UTC");
    assert_eq!(utc(1_798_761_600_000), "2027-01-01 00:00:00 UTC");
}

/// A folder that nobody else can open, as the operator makes one.
#[cfg(unix)]
fn private(folder: &Path) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o700)).unwrap();
}

/// Finding 53. Each author gets his rows together with his request, before he signs. So the
/// operator runs both commands once with an empty folder of signatures. The source lies before
/// the window then.
#[cfg(unix)]
#[test]
fn every_author_can_get_his_rows_before_anybody_signs() {
    let tmp = tempfile::tempdir().unwrap();
    private(tmp.path());
    let root = tmp.path().canonicalize().unwrap();
    let mut seat = Seat::new();
    seat.donor.height = FIRST - 50;
    let [nobody, consents, reviewed] = ["nobody", "consents", "review"].map(|name| root.join(name));
    std::fs::create_dir(&nobody).unwrap();
    private(&nobody);
    assemble(&seat.local(), window(), &nobody, &consents).unwrap();
    let files = |folder: &Path| {
        let names = PrivateDirectory::open(folder).unwrap().entries(9).unwrap();
        let names = names.into_iter().map(|name| name.into_string().unwrap());
        names.collect::<Vec<_>>()
    };
    assert_eq!(files(&consents), [RECORD, CONTRACT_SET]);

    // One contract with two rows, of which A changed one, one with a row, and one without any.
    // A stranger left an upload.
    let [first, second, third] = [1, 2, 3].map(address);
    let list = unread(&[(first.clone(), 2, true), (third.clone(), 1, false)]);
    let complete = String::from_utf8(list.file().1.to_vec()).unwrap();
    review(&seat.local(), &consents, &Ok(list), &reviewed).unwrap();
    assert_eq!(files(&reviewed), [ROWS.file, "consent-review.txt"]);
    let read = |file: &str| std::fs::read_to_string(reviewed.join(file)).unwrap();
    let mut counts = [
        format!("UNREAD ROWS contract={first} rows=3\n"),
        format!("UNREAD ROWS contract={third} rows=1\n"),
    ];
    counts.sort();
    assert_eq!(
        read("consent-review.txt"),
        format!(
            "consents=0 void=0 contract_changes=0 inside_window=no_consent source={} \
             admitted=false\n{}contracts_with_unread_rows=2 complete_list=archived-rows.txt\n",
            FIRST - 50,
            counts.concat()
        )
    );
    // The file has every row, also of others. An author finds his own by the end of the line.
    let rows = read(ROWS.file);
    assert_eq!(rows, complete);
    let of = |address: &ContractAddress| {
        let end = format!(" detail=\"contract={address}\"");
        rows.lines().filter(|line| line.ends_with(&end)).count()
    };
    assert_eq!([of(&first), of(&second), of(&third)], [3, 0, 1]);
    assert_eq!(rows.lines().count(), 5);
}

#[cfg(unix)]
#[test]
fn consents_collected_before_the_cut_are_verified_at_the_cut() {
    let tmp = tempfile::tempdir().unwrap();
    private(tmp.path());
    let root = tmp.path().canonicalize().unwrap();
    // The authors review an earlier source than the later cut.
    let mut early = Seat::new();
    early.donor.height = FIRST - 50;
    let ask = |seat: &Seat, name: &str| request(&seat.local(), window(), &root.join(name));
    ask(&early, "requests").unwrap();
    let mut late = Seat::new();
    late.donor.height = FIRST + 1;
    assert!(ask(&late, "late").is_err());

    let mut files = Vec::new();
    for (byte, seed) in [(11, 61), (12, 61), (13, 62)] {
        let name = hex::encode(id(byte));
        assert!(root.join("requests").join(format!("{name}.txt")).exists());
        for kind in ["", ".manifest"] {
            let request = root.join("requests").join(format!("{name}{kind}.bin"));
            let message = std::fs::read(request).unwrap();
            let signature = Signature::new(author(seed).private_key(), &message);
            files.push((format!("{name}{kind}.sig"), signature.payload().to_vec()));
        }
    }
    let publish_all = |name: &str, files: &[(String, Vec<u8>)]| {
        let files: Vec<_> = files
            .iter()
            .map(|(name, bytes)| (name.as_str(), bytes.as_slice()))
            .collect();
        publish(&root.join(name), &files).unwrap();
        root.join(name)
    };
    let combine = |signatures: &Path, output: &str| {
        assemble(&early.local(), window(), signatures, &root.join(output))
    };
    let complete = publish_all("signatures", &files);
    combine(&complete, "record").unwrap();
    assert!(combine(&complete, "record").is_err());
    let stored = std::fs::read(root.join("record").join(RECORD)).unwrap();
    assert!(early.outcome(&stored).0.is_empty());
    assert_eq!(Seat::new().outcome(&stored).0, [11, 12, 13]);

    // Any subset of the authors can be assembled, a foreign or wrong file cannot.
    let partial = publish_all("partial", &files[..4]);
    combine(&partial, "two").unwrap();
    let two = std::fs::read(root.join("two").join(RECORD)).unwrap();
    // The exact manifest messages of the signers stay beside the record.
    for (byte, kept) in [(11, true), (12, true), (13, false)] {
        let name = format!("{}.manifest.bin", hex::encode(id(byte)));
        let copy = std::fs::read(root.join("two").join(&name)).ok();
        let asked = std::fs::read(root.join("requests").join(&name)).unwrap();
        assert_eq!(copy, kept.then_some(asked));
    }
    assert_eq!(Seat::new().outcome(&two).0, [11, 12]);
    // Nobody signed. The record is still valid and leaves nothing callable.
    let nobody = root.join("nobody");
    std::fs::create_dir(&nobody).unwrap();
    private(&nobody);
    combine(&nobody, "zero").unwrap();
    let zero = std::fs::read(root.join("zero").join(RECORD)).unwrap();
    assert!(Seat::new().outcome(&zero).0.is_empty());
    // Each of the two messages needs its own signature.
    for index in 0..2 {
        let mut wrong = files.clone();
        wrong[index].1 = files[1 - index].1.clone();
        let wrong = publish_all(&format!("wrong-{index}"), &wrong);
        assert!(combine(&wrong, "none").is_err());
        let mut missing = files.clone();
        missing.remove(index);
        let missing = publish_all(&format!("missing-{index}"), &missing);
        assert!(combine(&missing, "none").is_err());
    }
    files.push(("unreviewed.sig".to_owned(), vec![0; 64]));
    assert!(combine(&publish_all("extra", &files), "none").is_err());
    assert!(!root.join("none").exists());

    // A later review reports a quiet window, then an unrelated deployment, then a rebuild.
    let look_at = |seat: &Seat, rows: &Result<List>, name: &str| {
        let result = review(&seat.local(), &root.join("record"), rows, &root.join(name));
        let read = |file: &str| std::fs::read_to_string(root.join(name).join(file));
        let report = read("consent-review.txt").unwrap();
        (result.is_ok(), report, read(ROWS.file).ok())
    };
    // Rows that no rule can convert, in two contracts by turns.
    let unread = |count: usize| {
        let rows = (0..count).map(|index| Listed {
            line: format!("row {index}"),
            table: "smart_contract_state",
            reason: "a synthetic reason",
            owners: Vec::new(),
            sum: None,
            named_by_others: true,
            kept: Some(Kept::Contract(format!("contract-{}", index % 2))),
        });
        List::new(&ROWS, rows.collect())
    };
    let look = |seat: &Seat, name: &str| {
        let (quiet, report, _) = look_at(seat, &unread(0), name);
        (quiet, report)
    };
    let (quiet, report) = look(&Seat::new(), "quiet");
    assert!(quiet, "{report}");
    assert!(report.contains("void=0 contract_changes=0 inside_window=true"));
    assert!(report.ends_with("\ncontracts_with_unread_rows=0 complete_list=archived-rows.txt\n"));
    // A person must see them for each contract, but they void nothing.
    let (quiet, report, list) = look_at(&Seat::new(), &unread(3), "unread");
    assert!(quiet, "{report}");
    assert!(report.contains("void=0 contract_changes=0 inside_window=true"));
    assert!(report.ends_with(
        "\nUNREAD ROWS contract=contract-0 rows=2\nUNREAD ROWS contract=contract-1 rows=1\n\
         contracts_with_unread_rows=2 complete_list=archived-rows.txt\n"
    ));
    assert_eq!(list.unwrap(), "row 0\nrow 1\nrow 2\n");
    // Without the list nobody knows whether there are such rows.
    let (quiet, report, list) = look_at(&Seat::new(), &Err("1093".into()), "unknown");
    assert!(!quiet && list.is_none());
    assert!(report.ends_with("\nUNREAD ROWS are not known at this source: 1093\n"));
    let mut busy = Seat::new();
    let rows = [bound().as_slice(), &[row(4, 44)]].concat();
    busy.contracts = contracts(&source(&rows)).unwrap();
    let (quiet, report) = look(&busy, "busy");
    assert!(!quiet);
    // The new program and its new address are two changes.
    assert!(report.contains("void=0 contract_changes=2"), "{report}");
    assert!(report.contains(&format!("address={} change=added", address(4))));
    let mut rebuilt = Seat::new();
    rebuilt.release = release::example(9, 2, 5);
    let (quiet, report) = look(&rebuilt, "rebuilt");
    assert!(!quiet);
    assert!(report.contains("void=3 contract_changes=0"), "{report}");
    let mut moved = Seat::new();
    moved.contracts = contracts(&source(&[row(1, 44), row(2, 12), row(3, 13)])).unwrap();
    let (quiet, report) = look(&moved, "moved");
    assert!(!quiet);
    assert!(report.contains("void=1 "), "{report}");
    assert!(report.contains(&void_line(11)), "{report}");
    let updated = format!("address={} change=updated", address(1));
    assert_eq!(report.matches(&updated).count(), 1, "{report}");

    // Supplied images are read from their private directory, and only admissible ones.
    assert!(supplied(&root).unwrap().is_empty());
    let name = format!("{}.to", hex::encode(id(13)));
    publish(&root.join(SUPPLIED), &[(&name, &program(23))]).unwrap();
    let refusal = supplied(&root).err().unwrap().to_string();
    assert!(refusal.contains("not admissible"), "{refusal}");

    // A program from the current compiler is admitted, and not under another ABI.
    let admitted = Image::admit(CURRENT.to_vec()).unwrap();
    assert_eq!(admitted.code, CURRENT);
    let mut retired = CURRENT.to_vec();
    retired[16] ^= 1;
    assert!(Image::admit(retired).is_err());
}
