//! Operation 2, operation 4 and the snapshot at A+1. All keys and values are synthetic.
use std::path::PathBuf;

use iroha_adoption_import::taira_cut::{
    CarriedState, RunBlock, SourceCut,
    lanes::{self, Lane, LaneEpoch, LanePoint, LaneState, Unexecuted},
    requests::{RUNTIME_DOMAIN, SuccessorChange},
};
use iroha_crypto::{Hash, HashOf};
use iroha_data_model::{
    NetworkId,
    runtime::{definition::SelectionId, lifecycle::ChangeSetId},
    sumeragi_finality::taira_history::{
        TairaEncodingBoundaryV1,
        migration::{FOUNDATION_BLOCK, FOUNDATION_HEIGHT, TairaMigrationEvidenceV1},
    },
};
use iroha_model_base::chain::ChainId;
use norito::codec::Encode as _;

use super::{
    snapshot::{
        MANIFEST, MERKLE, Manifest, NO_FOLDER, OTHER_DIGEST, OTHER_FILES,
        OTHER_KEY as OTHER_SNAPSHOT_KEY, OTHER_MANIFEST, OTHER_PAYLOAD, signing_digest,
    },
    tests::{Seat, config, key, pin},
    *,
};

const A: u64 = 22_600;
const PAYLOAD: &[u8] = b"{\"synthetic\":\"State at A+1\"}";

fn sha(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

fn hash<T>(tag: u8) -> HashOf<T> {
    HashOf::from_untyped_unchecked(Hash::prehashed([tag; 32]))
}

fn pairs() -> [KeyPair; 4] {
    [1, 2, 3, 4].map(|seed| KeyPair::from_seed(vec![seed; 32], Algorithm::BlsNormal))
}

fn signatures(message: &[u8]) -> [Signature; 4] {
    pairs().map(|pair| Signature::new(pair.private_key(), message))
}

/// Complete choices. The first of the four validators is the key with seed 1.
pub(super) fn choices() -> Choices {
    let tip = LanePoint {
        height: 9,
        block: [31; 32],
        result: [32; 32],
    };
    let lanes = vec![Lane {
        lane: 5,
        dataspace: 105,
        incarnation: [33; 32],
        instance: [34; 32],
        committee: [35; 32],
        epoch: LaneEpoch {
            epoch: 0,
            context: [36; 32],
        },
        state: LaneState::Active,
        frames: 9,
        tip,
        cursor: Some(tip),
        last_merge: 0,
        unexecuted: Unexecuted {
            count: 4,
            sha256: [37; 32],
        },
    }];
    Choices {
        source: SourceCut {
            network: TAIRA_NETWORK_ID_V1,
            foundation_height: FOUNDATION_HEIGHT,
            foundation_block: FOUNDATION_BLOCK,
            height: A,
            block: [7; 32],
            result: [2; 32],
            consensus: [3; 32],
            execution_world: [4; 32],
            post_state: [5; 32],
            snapshot_sha256: [6; 32],
            npos_sha256: [8; 32],
            history: [[9; 32]; 4],
            committee: pairs().map(|pair| pair.public_key().clone()),
        },
        chain: TAIRA_CHAIN_ID_V1.to_owned(),
        carried: CarriedState {
            source_snapshot: [6; 32],
            converted_state: [12; 32],
            published_source: [13; 32],
            monetary_rows: [14; 32],
            external_index: [9; 32],
            external_receipts: [9; 32],
            all_index: [9; 32],
            all_receipts: [9; 32],
            obligations: [15; 32],
        },
        runtime_certificate_sha256: [16; 32],
        release_sha256: [17; 32],
        dispositions_sha256: [18; 32],
        refused_triggers: iroha_adoption_import::taira_cut::SignedList::default(),
        stopped_sponsorships: iroha_adoption_import::taira_cut::SignedList::default(),
        lanes_sha256: sha(&lanes::encode(&lanes, A).unwrap()),
        lanes,
        reservations: iroha_adoption_import::taira_cut::ReservationTable {
            count: 87,
            sha256: [19; 32],
        },
        accepted_offline_remainders: Vec::new(),
        transactions: [[22; 32], [23; 32]],
        // The one that operation 1 of these tests names.
        evidence: [67; 32],
        replaces: [0; 32],
    }
}

fn signed_choices() -> SignedChoices {
    let choices = choices();
    let message = choices.signing_bytes().unwrap();
    SignedChoices::assemble(choices, signatures(&message)).unwrap()
}

fn facts() -> RunFacts {
    RunFacts {
        choices_sha256: signed_choices().sha256(),
        first: RunBlock {
            height: A + 1,
            block: [41; 32],
            result: [42; 32],
        },
        second: RunBlock {
            height: A + 2,
            block: [43; 32],
            result: [44; 32],
        },
        target_snapshot: sha(PAYLOAD),
        published_target: [46; 32],
        target_context: [49; 32],
    }
}

/// The fields of operation 4 in their order. Only the walk through the real archive can fill
/// the type of the data model, so a test writes the same bytes for its own committee.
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

impl Statement {
    fn new() -> Self {
        Self::of(&signed_choices(), &facts())
    }

    /// The statement of these choices and of this run.
    fn of(signed: &SignedChoices, facts: &RunFacts) -> Self {
        let source = signed.choices().source.clone();
        Self {
            boundary: TairaEncodingBoundaryV1 {
                network: network(),
                foundation_height: source.foundation_height,
                foundation_block: HashOf::from_untyped_unchecked(Hash::prehashed(
                    source.foundation_block,
                )),
                last_archived: source.height,
                archived_block: hash(7),
                archived_result: source.result,
                current_block: hash(41),
                current_result: facts.first.result,
            },
            source_consensus: source.consensus,
            source_execution_world: source.execution_world,
            source_state: source.post_state,
            committee: source.committee,
            evidence: signed.evidence(facts).unwrap(),
        }
    }

    fn message(&self) -> Vec<u8> {
        let domain = purpose("migration").unwrap().domain;
        let prefix = [domain, TAIRA_CHAIN_ID_V1.as_bytes()].concat();
        norito::encode_canonical_with_prefix(self, &prefix).unwrap()
    }
}

fn network() -> NetworkId {
    NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::prehashed(
        TAIRA_NETWORK_ID_V1,
    )))
}

/// The seat of the first validator.
fn seat() -> (Seat, PublicKey) {
    let (public, private) = key(1, Algorithm::BlsNormal);
    (Seat::new(&config(&public, &private)), public)
}

#[test]
fn operation_2_is_read_completely_before_the_key() {
    let (seat, public) = seat();
    let (stranger, _) = key(9, Algorithm::BlsNormal);
    let message = choices().signing_bytes().unwrap();
    let shown = values("release", &message, &public, &[]).unwrap();
    assert_eq!(shown, choices().lines());
    for value in [[13; 32], [17; 32], [19; 32], [22; 32], [23; 32]] {
        assert!(shown.iter().any(|line| line.contains(&hex::encode(value))));
    }
    // Also the values that an earlier version left out: the foundation, the three roots, the
    // consensus records, the history, the lane and the four validators.
    let text = shown.join("\n");
    for value in [3, 4, 5, 8, 9, 31, 32, 33, 34, 35, 36, 37] {
        assert!(text.contains(&hex::encode([value; 32])), "{value}");
    }
    assert!(text.contains(&hex::encode(FOUNDATION_BLOCK)));
    assert!(text.contains(&FOUNDATION_HEIGHT.to_string()));
    assert!(text.contains("4 CERTIFIED TRANSACTIONS WERE NEVER EXECUTED"));
    for pair in pairs() {
        assert!(text.contains(&pair.public_key().to_string()));
    }
    assert_eq!(
        values("release", &message, &stranger, &[]),
        Err(OTHER_VALIDATOR)
    );
    assert_eq!(
        values("release", &message, &public, &["extra".to_owned()]),
        Err(USAGE)
    );
    // The frame, the network and the reviewed digest are right. One rule is broken.
    let mut broken = choices();
    broken.runtime_certificate_sha256 = [0; 32];
    let broken =
        norito::encode_canonical_with_prefix(&broken, purpose("release").unwrap().domain).unwrap();
    check("release", &broken, &pin(&broken)).unwrap();
    seat.write("request.bin", &broken);
    let refusal = seat
        .run(&[
            "release",
            "@request.bin",
            &pin(&broken),
            &public.to_string(),
            "@absent.toml",
            "@0.sig",
        ])
        .unwrap_err();
    assert!(refusal.starts_with("operation 1 comes first"), "{refusal}");
    assert_eq!(seat.files(), 2);
}

#[test]
fn operation_4_is_signed_only_with_the_choices_that_it_repeats() {
    let (seat, public) = seat();
    let request = Statement::new().message();
    seat.write("request.bin", &request);
    seat.write(
        "authorization.norito",
        &signed_choices().to_bytes().unwrap(),
    );
    seat.write("run-facts.norito", &facts().to_bytes().unwrap());
    let call = |request: &[u8], choices: &[&str], output: &str| {
        seat.write("request.bin", request);
        let (digest, name) = (pin(request), public.to_string());
        let mut args = vec![
            "migration",
            "@request.bin",
            &digest,
            &name,
            "@live.toml",
            output,
        ];
        args.extend(choices);
        seat.run(&args)
    };
    let own = ["@authorization.norito", "@run-facts.norito"];
    assert_eq!(call(&request, &[], "@0.sig").err(), Some(NO_CHOICES));
    assert_eq!(call(&request, &own[..1], "@0.sig").err(), Some(NO_FACTS));
    for foreign in [
        ["@absent", own[1]],
        [own[0], "@absent"],
        [own[0], "@live.toml"],
        [own[1], own[0]],
    ] {
        assert!(call(&request, &foreign, "@0.sig").is_err());
    }
    assert_eq!(
        call(&request, &[own[0], own[1], "@live.toml"], "@0.sig").err(),
        Some(USAGE)
    );
    // The statement is complete, but it does not repeat what the four validators chose.
    let changes: [fn(&mut Statement); 4] = [
        |statement| statement.evidence.release[0] ^= 1,
        |statement| statement.evidence.authorization[0] ^= 1,
        |statement| statement.evidence.reservations_count += 1,
        |statement| statement.boundary.archived_result[0] ^= 1,
    ];
    for change in changes {
        let mut other = Statement::new();
        change(&mut other);
        let refusal = call(&other.message(), &own, "@0.sig").unwrap_err();
        assert!(refusal.contains("signed choices"), "{refusal}");
    }
    // The statement repeats the choices, but another run of the four made these blocks.
    let runs: [fn(&mut RunFacts); 7] = [
        |facts| facts.first.block = [47; 32],
        |facts| facts.first.result[0] ^= 1,
        |facts| facts.second.block = [47; 32],
        |facts| facts.second.result[0] ^= 1,
        |facts| facts.target_snapshot[0] ^= 1,
        |facts| facts.published_target[0] ^= 1,
        |facts| facts.target_context[0] ^= 1,
    ];
    for change in runs {
        let mut other = facts();
        change(&mut other);
        seat.write("run-facts.norito", &other.to_bytes().unwrap());
        assert_eq!(call(&request, &own, "@0.sig").err(), Some(OTHER_FACTS));
    }
    seat.write("run-facts.norito", &facts().to_bytes().unwrap());
    assert!(!seat.path("0.sig").exists());

    call(&request, &own, "@0.sig").unwrap();
    let signature = std::fs::read(seat.path("0.sig")).unwrap();
    let signature = Signature::try_from_bytes(&signature).unwrap();
    signature.verify(&public, &request).unwrap();
    let own = ["authorization.norito", "run-facts.norito"]
        .map(|name| seat.path(name).to_str().unwrap().to_owned());
    let shown = values("migration", &request, &public, &own).unwrap();
    let plan = TairaMigrationPlanV1::from_signing_bytes(&request).unwrap();
    assert_eq!(shown, statement_lines(&plan));
    // The facts of the run stand together in it, in the words of the run.
    let made = facts().lines();
    assert!(shown.windows(made.len()).any(|part| part == made));
    let (stranger, _) = key(9, Algorithm::BlsNormal);
    assert_eq!(
        values("migration", &request, &stranger, &own),
        Err(OTHER_VALIDATOR)
    );
}

/// Operation 1 in its real layout. The node engine keeps the type private.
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

fn runtime() -> Vec<u8> {
    runtime_for([17; 32])
}

/// Operation 1 for the release with this digest.
fn runtime_for(release: [u8; 32]) -> Vec<u8> {
    let request = Runtime {
        scope: Scope {
            genesis: TAIRA_NETWORK_ID_V1,
            source_height: A,
            source_block: [7; 32],
            source_snapshot_sha256: [6; 32],
            closed_journal_sha256: [61; 32],
            first_height: A + 1,
            predecessor: [62; 32],
            successor: [63; 32],
            services: [64; 32],
            draft_sha256: [65; 32],
        },
        committee: pairs().map(|pair| pair.public_key().clone()),
        runtime_release: [66; 32],
        package_sha256: release,
        qualification: [67; 32],
    };
    norito::encode_canonical_with_prefix(&request, RUNTIME_DOMAIN).unwrap()
}

fn successor() -> Vec<u8> {
    SuccessorRelease {
        network: TAIRA_NETWORK_ID_V1,
        committee: pairs().map(|pair| pair.public_key().clone()),
        predecessor_approval: [71; 32],
        predecessor_release: [72; 32],
        release: [73; 32],
        active: SelectionId([74; 32]),
        change: Some(SuccessorChange {
            id: ChangeSetId([75; 32]),
            sha256: [76; 32],
            effective_height: A + 900,
        }),
        after: A + 2,
    }
    .signing_bytes()
    .unwrap()
}

/// Operation 1 and a later release are shown in plain words too, and only for a validator that
/// they name.
#[test]
fn the_two_approvals_beside_the_cut_are_read_completely() {
    let (seat, public) = seat();
    let (stranger, _) = key(9, Algorithm::BlsNormal);
    for (name, message, tags) in [
        (
            "runtime",
            runtime(),
            &[6_u8, 7, 17, 61, 62, 63, 64, 65, 66, 67][..],
        ),
        ("successor", successor(), &[71, 72, 73, 74, 75, 76]),
    ] {
        let text = values(name, &message, &public, &[]).unwrap().join("\n");
        for tag in tags {
            assert!(text.contains(&hex::encode([*tag; 32])), "{name} {tag}");
        }
        for pair in pairs() {
            assert!(text.contains(&pair.public_key().to_string()));
        }
        assert_eq!(values(name, &message, &stranger, &[]), Err(OTHER_VALIDATOR));
        seat.write("request.bin", &message);
        let output = format!("@{name}.sig");
        let (digest, validator) = (pin(&message), public.to_string());
        let args = [
            name,
            "@request.bin",
            &digest,
            &validator,
            "@live.toml",
            &output,
        ];
        seat.run(&args).unwrap();
        let signature = std::fs::read(seat.path(&output[1..])).unwrap();
        let signature = Signature::try_from_bytes(&signature).unwrap();
        signature.verify(&public, &message).unwrap();
    }
    // The frame and the network are right, but the rest is no request.
    let bare = super::tests::message("runtime");
    check("runtime", &bare, &pin(&bare)).unwrap();
    assert!(values("runtime", &bare, &public, &[]).is_err());
}

/// `show` prints the text that the signature prints, needs no key and writes nothing. The
/// signature prints it before it opens the file with the key.
#[test]
fn show_prints_exactly_the_text_of_the_signature_without_a_key() {
    let (seat, public) = seat();
    let name = public.to_string();
    let files = [
        ("runtime.bin", runtime()),
        ("release.bin", choices().signing_bytes().unwrap()),
        ("successor.bin", successor()),
        ("migration.bin", Statement::new().message()),
        ("authorization.norito", signed_choices().to_bytes().unwrap()),
        ("run-facts.norito", facts().to_bytes().unwrap()),
    ];
    for (file, bytes) in &files {
        seat.write(file, bytes);
    }
    let count = seat.files();
    for (index, (_, bytes)) in files[..4].iter().enumerate() {
        let purpose = ["runtime", "release", "successor", "migration"][index];
        let request = format!("@{purpose}.bin");
        let digest = pin(bytes);
        let own: &[&str] = if purpose == "migration" {
            &["@authorization.norito", "@run-facts.norito"]
        } else {
            &[]
        };
        let start = [purpose, &request, &digest, &name];
        let (shown, noted) = seat.run_and_note(&[&["show"][..], &start[..], own].concat());
        let shown = shown.unwrap();
        assert_eq!(noted, "");
        assert!(shown.starts_with(&format!(
            "to sign: object={}",
            super::purpose(purpose).unwrap().object
        )));
        assert!(shown.lines().count() > 12);
        assert!(
            shown
                .bytes()
                .all(|byte| matches!(byte, b'\n' | b' '..=b'~'))
        );
        // The key cannot be read, but the text is already there.
        let sign = |config| seat.run_and_note(&[&start[..], &[config, "@new.sig"], own].concat());
        let (refused, noted) = sign("@absent.toml");
        assert_eq!(refused.err(), Some(NO_CONFIG));
        assert_eq!(noted, format!("{shown}\n"));
        assert_eq!(seat.files(), count);
        let (signed, noted) = sign("@live.toml");
        signed.unwrap();
        assert_eq!(noted, format!("{shown}\n"));
        std::fs::remove_file(seat.path("new.sig")).unwrap();
        // A refused request shows nothing.
        let other = pin(b"other");
        let start = [purpose, &request, &other, &name];
        let (refused, noted) = seat.run_and_note(&[&["show"][..], &start[..], own].concat());
        assert!(refused.is_err() && noted.is_empty());
    }
    for bad in [
        &["show"][..],
        &["show", "check", &name, "@live.toml"],
        &["show", "snapshot"],
        &["show", "consent", "@release.bin", "0", &name],
    ] {
        assert!(seat.run(bad).is_err());
    }
}

/// The program signs nothing that it could not show.
#[test]
fn a_text_that_cannot_be_written_stops_the_signature() {
    struct Closed;
    impl Write for Closed {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(std::io::ErrorKind::BrokenPipe.into())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let (seat, public) = seat();
    let message = choices().signing_bytes().unwrap();
    seat.write("request.bin", &message);
    let path = |name: &str| seat.path(name).to_str().unwrap().to_owned();
    let args = [
        "release".to_owned(),
        path("request.bin"),
        pin(&message),
        public.to_string(),
        path("live.toml"),
        path("0.sig"),
    ];
    assert_eq!(run(&args, &mut Closed).err(), Some(NOT_SHOWN));
    assert!(!seat.path("0.sig").exists());
    let result = run(&args, &mut Vec::new()).unwrap();
    assert_eq!(
        write_line(&mut Closed, &result).unwrap_err().kind(),
        std::io::ErrorKind::BrokenPipe
    );
    assert!(seat.path("0.sig").is_file());
}

/// One seat with a finished snapshot folder and the signed operation 4.
struct Finished {
    seat: Seat,
    public: PublicKey,
    folder: String,
    pin: String,
}

fn manifest() -> Manifest {
    Manifest {
        version: 1,
        payload_len: PAYLOAD.len() as u64,
        chain_id: TAIRA_CHAIN_ID_V1.parse::<ChainId>().unwrap(),
        network_id: network(),
        committed_height: A + 1,
        tip_hash: Some(hash(41)),
        sccp_policy_hash: [51; 32],
    }
}

impl Finished {
    fn new(change: fn(&mut Manifest)) -> Self {
        let (seat, public) = seat();
        let statement = Statement::new().message();
        let certificate = TairaMigrationPlanV1::from_signing_bytes(&statement)
            .unwrap()
            .assemble(signatures(&statement))
            .unwrap()
            .to_bytes()
            .unwrap();
        seat.write("statement.bin", &statement);
        seat.write("certificate.norito", &certificate);
        let folder = hex::encode(sha(PAYLOAD));
        std::fs::create_dir(seat.path(&folder)).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let private = std::fs::Permissions::from_mode(0o700);
            std::fs::set_permissions(seat.path("."), private.clone()).unwrap();
            std::fs::set_permissions(seat.path(&folder), private).unwrap();
        }
        let mut manifest = manifest();
        change(&mut manifest);
        let manifest = manifest.encode();
        let finished = Self {
            pin: hex::encode(signing_digest(&sha(PAYLOAD), &manifest)),
            seat,
            public,
            folder,
        };
        finished.put("snapshot.data", PAYLOAD);
        finished.put(
            "snapshot.sha256",
            format!("{}\n", finished.folder).as_bytes(),
        );
        finished.put(MANIFEST, &manifest);
        finished.put(MERKLE, b"{}");
        finished
    }

    fn file(&self, name: &str) -> PathBuf {
        self.seat
            .path(&self.folder)
            .canonicalize()
            .unwrap()
            .join(name)
    }

    fn put(&self, name: &str, bytes: &[u8]) {
        let _ = std::fs::remove_file(self.file(name));
        publish(&self.file(name), bytes).unwrap();
    }

    fn sign_as(&self, public: &PublicKey, pin: &str) -> Result<String> {
        let folder = self.seat.path(&self.folder).canonicalize().unwrap();
        self.seat.run(&[
            "snapshot",
            folder.to_str().unwrap(),
            pin,
            "@statement.bin",
            "@certificate.norito",
            &public.to_string(),
            "@live.toml",
        ])
    }

    fn sign(&self) -> Result<String> {
        self.sign_as(&self.public, &self.pin)
    }

    /// The text of `show`, and what the signature says before it opens the key.
    fn show_and_note(&self, config: &str) -> (String, String) {
        let folder = self.seat.path(&self.folder).canonicalize().unwrap();
        let name = self.public.to_string();
        let start = [
            "snapshot",
            folder.to_str().unwrap(),
            &self.pin,
            "@statement.bin",
            "@certificate.norito",
            &name,
        ];
        let shown = self
            .seat
            .run(&[&["show"][..], &start[..]].concat())
            .unwrap();
        let (_, noted) = self.seat.run_and_note(&[&start[..], &[config]].concat());
        (shown, noted)
    }

    fn unsigned(&self) -> bool {
        !self.file("snapshot.sig").exists()
    }
}

#[test]
fn the_snapshot_of_operation_4_gets_one_signature_over_the_nodes_digest() {
    let finished = Finished::new(|_| {});
    // `show` needs no key, signs nothing and prints the text of the signature.
    let (shown, noted) = finished.show_and_note("@absent.toml");
    assert_eq!(noted, format!("{shown}\n"));
    assert!(finished.unsigned());
    for value in [
        finished.folder.clone(),
        finished.pin.clone(),
        hex::encode(TAIRA_NETWORK_ID_V1),
        hex::encode(hash::<()>(41).as_ref()),
        hex::encode([51; 32]),
        format!("first_new_block={}", A + 1),
        format!("Chain               {TAIRA_CHAIN_ID_V1}"),
        format!("Payload, bytes      {}", PAYLOAD.len()),
        "Manifest version    1".to_owned(),
    ] {
        assert!(shown.contains(&value), "{value}");
    }
    let said = finished.sign().unwrap();
    assert!(said.contains(&finished.pin));
    let text = std::fs::read_to_string(finished.file("snapshot.sig")).unwrap();
    // The node accepts only lowercase digits without a line end.
    assert_eq!(text.len(), 2 * SIGNATURE);
    assert_eq!(text, text.to_lowercase());
    let signature = Signature::try_from_bytes(&hex::decode(&text).unwrap()).unwrap();
    let manifest = std::fs::read(finished.file(MANIFEST)).unwrap();
    let digest: [u8; 32] = Sha256::digest(
        [
            b"iroha:snapshot-bundle:v1\0".as_slice(),
            &sha(PAYLOAD),
            &sha(&manifest),
        ]
        .concat(),
    )
    .into();
    signature.verify(&finished.public, &digest).unwrap();
    // A second run signs nothing again and changes nothing.
    assert_eq!(finished.sign().err(), Some(OTHER_FILES));
    let after = std::fs::read_to_string(finished.file("snapshot.sig")).unwrap();
    assert_eq!(after, text);
}

#[test]
fn a_snapshot_that_operation_4_does_not_name_is_refused() {
    let finished = Finished::new(|_| {});
    finished.put("snapshot.data", b"another State at A+1");
    assert_eq!(finished.sign().err(), Some(OTHER_PAYLOAD));
    finished.put("snapshot.data", PAYLOAD);
    finished.put(
        "snapshot.sha256",
        format!("{}\n", "0".repeat(64)).as_bytes(),
    );
    assert_eq!(finished.sign().err(), Some(OTHER_PAYLOAD));
    finished.put(
        "snapshot.sha256",
        format!("{}\n", finished.folder).as_bytes(),
    );
    // The digest to sign must be the one that the run reported.
    let other = "0".repeat(64);
    assert_eq!(
        finished.sign_as(&finished.public, &other).err(),
        Some(OTHER_DIGEST)
    );
    finished.put("unknown", b"x");
    assert_eq!(finished.sign().err(), Some(OTHER_FILES));
    std::fs::remove_file(finished.file("unknown")).unwrap();
    std::fs::remove_file(finished.file(MERKLE)).unwrap();
    assert_eq!(finished.sign().err(), Some(OTHER_FILES));
    assert!(finished.unsigned());

    let changes: [fn(&mut Manifest); 7] = [
        |manifest| manifest.version = 2,
        |manifest| manifest.payload_len += 1,
        |manifest| manifest.chain_id = "other".parse().unwrap(),
        |manifest| manifest.network_id = NetworkId::from_genesis_hash(hash(9)),
        // The State at A or at A+2, and another block A+1.
        |manifest| manifest.committed_height = A,
        |manifest| manifest.committed_height = A + 2,
        |manifest| manifest.tip_hash = Some(hash(43)),
    ];
    for change in changes {
        // The digest fits the manifest, so only the comparison with operation 4 refuses it.
        let other = Finished::new(change);
        assert_eq!(other.sign().err(), Some(OTHER_MANIFEST));
        assert!(other.unsigned());
    }
}

#[test]
fn a_snapshot_needs_operation_4_with_this_validators_own_signature() {
    let finished = Finished::new(|_| {});
    let (stranger, _) = key(9, Algorithm::BlsNormal);
    assert_eq!(
        finished.sign_as(&stranger, &finished.pin).err(),
        Some(OTHER_VALIDATOR)
    );
    let certificate = std::fs::read(finished.seat.path("certificate.norito")).unwrap();
    let statement = std::fs::read(finished.seat.path("statement.bin")).unwrap();
    // The bare statement, a changed signature, and the statement of another run.
    finished.seat.write("certificate.norito", &statement);
    assert!(finished.sign().is_err());
    let mut changed = certificate.clone();
    let last = changed.len() - 1;
    changed[last] ^= 1;
    finished.seat.write("certificate.norito", &changed);
    assert!(finished.sign().is_err());
    finished.seat.write("certificate.norito", &certificate);
    let mut other = Statement::new();
    other.evidence.successor_result[0] ^= 1;
    finished.seat.write("statement.bin", &other.message());
    assert!(finished.sign().is_err());
    finished.seat.write("statement.bin", &statement);
    assert!(finished.unsigned());

    // With another snapshot key in the file, the node would refuse this signature.
    let live = std::fs::read_to_string(finished.seat.path("live.toml")).unwrap();
    let name = &finished.public;
    for (setting, allowed) in [
        (format!("verification_public_key = \"{stranger}\""), false),
        ("signing_private_key = \"x\"".to_owned(), false),
        (format!("verification_public_key = \"{name}\""), true),
    ] {
        let text = format!("{live}\n[snapshot]\n{setting}\n");
        finished.seat.write("live.toml", text.as_bytes());
        let refusal = finished.sign().err();
        assert_eq!(refusal, (!allowed).then_some(OTHER_SNAPSHOT_KEY));
    }
    assert!(!finished.unsigned());
    std::fs::remove_dir_all(finished.seat.path(&finished.folder)).unwrap();
    let missing = finished.seat.path(&finished.folder);
    let args = [
        "snapshot",
        missing.to_str().unwrap(),
        &finished.pin,
        "@statement.bin",
        "@certificate.norito",
        &name.to_string(),
        "@live.toml",
    ];
    assert_eq!(finished.seat.run(&args).err(), Some(NO_FOLDER));
}

#[path = "vectors.rs"]
mod vectors;
