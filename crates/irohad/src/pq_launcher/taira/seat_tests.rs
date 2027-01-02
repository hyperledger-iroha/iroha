//! Seat selection and key admission over disposable directories. Every key is derived
//! from a fixed test seed and belongs to no network.

use super::*;
use iroha_data_model::sumeragi_finality::taira_history::TairaEncodingBoundaryV1;

const LAST_PREDECESSOR: u64 = 28_800;

fn public(seed: u8, algorithm: Algorithm) -> PublicKey {
    KeyPair::try_from_seed(vec![seed; 32], algorithm)
        .unwrap()
        .public_key()
        .clone()
}

fn original() -> NetworkId {
    "hash:4978D0BD15FC32B834672B27BBD8A03653B1DF060A1EEE7E9374D29AF3886D91#6774"
        .parse()
        .unwrap()
}

fn foreign() -> NetworkId {
    NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(Hash::new(
        b"other chain",
    )))
}

#[test]
fn a_seat_of_the_original_network_never_starts_as_a_fresh_key() {
    let records = Path::new("no signing records");
    let error = admit_start(original(), records, true).unwrap_err();
    assert!(error.to_string().contains("keys have signed"), "{error}");
    admit_start(original(), records, false).unwrap();
    admit_start(foreign(), records, true).unwrap();
}

#[test]
fn only_one_process_uses_the_signing_records_of_an_original_seat() {
    let home = tempfile::tempdir().unwrap();
    let records = home.path().join("records");
    assert!(lock_records(&records).unwrap().is_none());
    std::fs::create_dir(&records).unwrap();
    let held = lock_records(&records).unwrap().unwrap();
    let error = admit_start(original(), &records, false).unwrap_err();
    assert!(error.to_string().contains("another process"), "{error}");
    // No other network looks at the folder.
    admit_start(foreign(), &records, false).unwrap();
    // The lock follows a folder that a declared restoration sets aside.
    let aside = home.path().join("records.aside");
    std::fs::rename(&records, &aside).unwrap();
    assert!(lock_records(&aside).is_err());
    drop(held);
    // An admitted start keeps the lock until its process ends.
    admit_start(original(), &aside, false).unwrap();
    assert!(lock_records(&aside).is_err());
}

/// One seat's working directory and the public facts of its configuration.
struct Seat {
    home: tempfile::TempDir,
    authority: PublicKey,
    predecessor: PublicKey,
}

impl Seat {
    fn new() -> Self {
        Self {
            home: tempfile::tempdir().unwrap(),
            authority: public(13, Algorithm::Ed25519),
            predecessor: public(17, Algorithm::BlsNormal),
        }
    }

    fn request(&self) -> SeatEnrollment {
        SeatEnrollment {
            network_id: original(),
            genesis_authority: self.authority.clone(),
            predecessor: self.predecessor.clone(),
            replicas: 3,
            retain_public_stock: true,
        }
    }

    fn enrolled() -> (Self, PublicKey) {
        let seat = Self::new();
        let key = enroll(seat.home.path(), seat.request()).unwrap();
        (seat, key)
    }

    /// An enrolled seat with its archive, boundary and voting change pins in place.
    fn commissioned() -> (Self, PublicKey) {
        let (seat, key) = Self::enrolled();
        seat.stage_archive();
        seat.pin(LAST_PREDECESSOR, &seat.assignment(&key));
        (seat, key)
    }

    fn root(&self) -> PrivateDirectory {
        OwnerDirectory::open(self.home.path())
            .unwrap()
            .open_private_child(ROOT)
            .unwrap()
    }

    fn stage_archive(&self) {
        let root = self.root();
        root.create_child("taira-history").unwrap();
        let hash = |label: &[u8]| iroha_crypto::HashOf::from_untyped_unchecked(Hash::new(label));
        let boundary = TairaEncodingBoundaryV1 {
            network: original(),
            foundation_height: 2,
            foundation_block: hash(b"foundation"),
            last_archived: 3,
            archived_block: hash(b"archived"),
            archived_result: [3; 32],
            current_block: hash(b"current"),
            current_result: [4; 32],
        };
        root.write_atomic(
            "taira-encoding.norito",
            &encode(&boundary, 1024).unwrap(),
            PublishMode::CreateNew,
        )
        .unwrap();
    }

    fn execution(&self) -> PublicKey {
        let export = self.root().open_child(EXPORT).unwrap();
        decode::<(PublicKey, PublicKey)>(&export.read(ENROLLMENT, 8192).unwrap())
            .unwrap()
            .1
    }

    /// This seat third of four.
    fn assignment(&self, key: &PublicKey) -> (Vec<PublicKey>, Seats) {
        let mut keys = (1..=4)
            .map(|n| public(n, Algorithm::MlDsa))
            .collect::<Vec<_>>();
        let mut seats = (31..=34)
            .map(|n| {
                (
                    public(n, Algorithm::MlDsa),
                    public(n + 10, Algorithm::MlDsa),
                )
            })
            .collect::<Seats>();
        keys[2] = self.execution();
        seats[2].0 = key.clone();
        (keys, seats)
    }

    fn pin(&self, height: u64, (keys, seats): &(Vec<PublicKey>, Seats)) {
        let pins: TairaPins = (
            vec![1],
            original(),
            TAIRA_CHAIN_ID_V1.to_owned(),
            height,
            [1; 32],
            keys.clone(),
            seats.clone(),
        );
        self.root()
            .write_atomic(
                PINS,
                &encode(&pins, PIN_LIMIT).unwrap(),
                PublishMode::Replace,
            )
            .unwrap();
    }

    fn start(&self, key: &PublicKey) -> io::Result<Option<Successor>> {
        self.start_as(&Node {
            network: original(),
            chain: TAIRA_CHAIN_ID_V1,
            authority: &self.authority,
            key,
            validator: true,
        })
    }

    fn start_as(&self, node: &Node<'_>) -> io::Result<Option<Successor>> {
        successor(node, || Ok(self.home.path().to_owned()))
    }

    fn records(&self) -> FileRecordStore {
        FileRecordStore::open(
            self.home.path().join("sumeragi-records"),
            self.home.path().join("sumeragi-installation.log"),
        )
        .unwrap()
    }

    /// Records as the running predecessor leaves them.
    fn predecessor_records(&self) -> FileRecordStore {
        let store = self.records();
        register_generated_key(&store, &core_key(&self.predecessor).unwrap()).unwrap();
        store
    }

    fn marked(&self) -> bool {
        let custody = self.root().open_child(CUSTODY).unwrap();
        custody.read_optional(FRESH_KEY, 8192).unwrap().is_some()
    }
}

/// `Some(generated)` of the newest log entry that installs `key`.
fn generated(store: &FileRecordStore, key: &PublicKey) -> Option<bool> {
    let key = core_key(key).unwrap();
    store
        .log()
        .unwrap()
        .into_iter()
        .rev()
        .find_map(|entry| match entry {
            LogEntry::Key {
                key: installed,
                generated,
                ..
            } if installed == key => Some(generated),
            _ => None,
        })
}

fn refusal<T: std::fmt::Debug>(result: io::Result<T>) -> String {
    result.unwrap_err().to_string()
}

#[test]
fn migration_never_asks_for_another_network_directory() {
    let seat = Seat::new();
    let bls = seat.predecessor.clone();
    let mldsa = public(19, Algorithm::MlDsa);
    for key in [&bls, &mldsa] {
        let node = Node {
            network: foreign(),
            chain: TAIRA_CHAIN_ID_V1,
            authority: &seat.authority,
            key,
            validator: true,
        };
        let chosen = successor(&node, || panic!("the working directory was read"));
        assert!(chosen.unwrap().is_none());
    }
}

#[test]
fn original_or_nonvalidator_nodes_cannot_select_ordinary_custody() {
    let key = public(16, Algorithm::MlDsa);
    let authority = public(17, Algorithm::MlDsa);
    assert!(
        validate_local(&Enrollment {
            network_id: original(),
            genesis_authority: authority.clone(),
            validator: key.clone(),
            replicas: 3,
            retain_public_stock: true,
        })
        .is_err()
    );
    for (network, validator) in [(original(), true), (foreign(), false)] {
        let node = Node {
            network,
            chain: "seat",
            authority: &authority,
            key: &key,
            validator,
        };
        assert!(
            ordinary(&node, || panic!("unexpected custody access"))
                .unwrap()
                .is_none()
        );
    }
}

#[test]
fn taira_launcher_requires_the_enrolled_pq_opening_source_before_replay() -> io::Result<()> {
    use crate::startup_preparation::attach_signed_pq_beacon;
    use iroha_core::{
        kura::Kura,
        query::store::LiveQueryStore,
        state::{State, World},
    };
    use iroha_data_model::sumeragi_finality::test_fixtures::NativeFinalityFixture;
    use iroha_model_base::peer::PeerId;

    let fixture = NativeFinalityFixture::start_pq_beacon("taira-launch");
    let threshold = NativeFinalityFixture::start_mldsa_npos("other-schedule");
    let genesis = fixture.genesis();
    let state = State::new_for_testing(
        World::new(),
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    );
    attach_signed_pq_beacon(threshold.genesis(), &state, None).unwrap();
    assert!(attach_signed_pq_beacon(genesis, &state, None).is_err());
    let inert = PqFinalityArchiveV1::deferred(|_, _| panic!("premature commissioning"));
    assert!(attach_signed_pq_beacon(genesis, &state, Some(inert.as_ref())).is_err());
    assert!(!state.pq_beacon_custody_attached());

    let home = tempfile::tempdir()?;
    let cwd = || Ok(home.path().to_path_buf());
    let validator = &fixture.genesis_proof().committee[0].public_key;
    let authority = genesis
        .external_transactions()
        .next()
        .unwrap()
        .bound_authority_witness()
        .unwrap()
        .view()
        .single_public_key()
        .unwrap();
    let node = Node {
        network: fixture.network_id(),
        chain: fixture.chain_id(),
        authority: &authority,
        key: validator,
        validator: true,
    };
    assert!(ordinary(&node, cwd)?.is_none());
    crate::pq_launcher::enroll(
        home.path(),
        Enrollment {
            network_id: node.network,
            genesis_authority: authority.clone(),
            validator: validator.clone(),
            replicas: 3,
            retain_public_stock: true,
        },
        false,
    )?;
    // Enrollment precedes the operator's exchange of public pins.
    assert!(ordinary(&node, cwd).is_err());
    let root = OwnerDirectory::open(home.path())?.open_private_child(ROOT)?;
    let (_, execution): (PublicKey, PublicKey) =
        decode(&root.open_child(EXPORT)?.read(ENROLLMENT, 8192)?)?;
    let keys = vec![
        execution,
        public(85, Algorithm::MlDsa),
        public(86, Algorithm::MlDsa),
        public(87, Algorithm::MlDsa),
    ];
    // Publish the public roster in reverse file order. Authentication selects
    // the native order; the local custody folder never leaves this seat.
    use sha2::{Digest as _, Sha256};
    let wire = genesis.encode_wire().unwrap();
    let path = home.path().join("genesis.signed.nrt");
    std::fs::write(&path, &wire)?;
    let mut args = vec![
        "pins".to_owned(),
        "--genesis".into(),
        path.to_str().unwrap().to_owned(),
        "--genesis-sha256".into(),
        hex::encode(Sha256::digest(&wire)),
        "--network-id".into(),
        node.network.to_string(),
        "--chain".into(),
        node.chain.to_owned(),
    ];
    let enrollment = |index: usize, key: &PublicKey| -> io::Result<String> {
        let path = home.path().join(format!("seat-{index}.norito"));
        let validator = fixture.genesis_proof().committee[index].public_key.clone();
        std::fs::write(&path, encode(&(validator, key.clone()), 8192)?)?;
        Ok(path.to_str().unwrap().to_owned())
    };
    for (index, key) in keys.iter().enumerate().rev() {
        args.extend(["--enrollment".into(), enrollment(index, key)?]);
    }
    let install = |values: &[String]| {
        pins::Request::try_parse_from(values)
            .unwrap()
            .install(home.path())
    };
    assert!(install(&args[..args.len() - 2]).is_err());
    let mut wrong_hash = args.clone();
    wrong_hash[4] = "ff".repeat(32);
    assert!(install(&wrong_hash).is_err());
    let mut wrong_chain = args.clone();
    wrong_chain[8] = "untrimmed ".into();
    assert!(install(&wrong_chain).is_err());
    let mut repeated = args.clone();
    repeated[10] = args[12].clone();
    assert!(install(&repeated).is_err());
    for invalid in [
        &keys[2],
        validator,
        &authority,
        &public(80, Algorithm::Ed25519),
    ] {
        enrollment(1, invalid)?;
        assert!(install(&args).is_err());
    }
    enrollment(1, &keys[1])?;
    enrollment(0, &public(76, Algorithm::MlDsa))?;
    assert!(install(&args).is_err());
    enrollment(0, &keys[0])?;
    assert!(root.read_optional("pins.norito", PIN_LIMIT)?.is_none());
    install(&args)?;
    install(&args)?;
    let pins: Pins = (wire, node.network, node.chain.to_owned(), keys);
    let expected = encode(&pins, PIN_LIMIT)?;
    assert_eq!(
        root.read("pins.norito", PIN_LIMIT)?.as_slice(),
        expected.as_slice()
    );
    enrollment(3, &public(77, Algorithm::MlDsa))?;
    assert!(install(&args).is_err());
    assert_eq!(
        root.read("pins.norito", PIN_LIMIT)?.as_slice(),
        expected.as_slice()
    );
    assert!(
        ordinary(
            &Node {
                network: foreign(),
                ..node
            },
            cwd
        )
        .is_err()
    );
    assert!(
        ordinary(
            &Node {
                chain: "another",
                ..node
            },
            cwd
        )
        .is_err()
    );
    assert!(
        ordinary(
            &Node {
                key: &fixture.genesis_proof().committee[1].public_key,
                ..node
            },
            cwd
        )
        .is_err()
    );
    let seat = ordinary(&node, cwd)?.expect("complete ordinary seat");
    attach_signed_pq_beacon(genesis, &state, Some(seat.runtime.as_ref())).unwrap();
    assert!(state.pq_beacon_custody_attached());
    let source = RecoveredGenesisV1 {
        network: node.network,
        chain: node.chain.to_owned(),
        proof: fixture.genesis_proof().clone(),
    };
    let identity = NodeIdentity {
        node_id: PeerId::new(validator.clone()),
        config_fingerprint: Hash::new(b"Taira launcher test"),
    };
    let publisher = seat.runtime.open(&source, &identity)?;
    assert_eq!(publisher.next_height(), Some(2));
    assert!(seat.runtime.game_session_retention().is_some());
    Ok(())
}

#[test]
fn an_unenrolled_seat_starts_as_before() -> io::Result<()> {
    let seat = Seat::new();
    assert!(seat.start(&seat.predecessor)?.is_none());
    // The archive and any unrelated file are staged without an enrollment.
    let parent = OwnerDirectory::open(seat.home.path())?;
    let root = parent.create_private_child(ROOT)?;
    seat.stage_archive();
    root.write_atomic("notes", &[1], PublishMode::CreateNew)?;
    assert!(seat.start(&seat.predecessor)?.is_none());
    // An ML-DSA-65 validator would vote without publishing certificates.
    let mldsa = public(19, Algorithm::MlDsa);
    assert!(refusal(seat.start(&mldsa)).contains("no enrollment"));
    let observer = Node {
        network: original(),
        chain: TAIRA_CHAIN_ID_V1,
        authority: &seat.authority,
        key: &mldsa,
        validator: false,
    };
    assert!(seat.start_as(&observer)?.is_none());
    Ok(())
}

#[test]
fn enrollment_generates_distinct_private_keys_once_beside_the_archive() -> io::Result<()> {
    let seat = Seat::new();
    OwnerDirectory::open(seat.home.path())?.create_private_child(ROOT)?;
    seat.stage_archive();
    let mut wrong = seat.request();
    wrong.network_id = foreign();
    assert!(enroll(seat.home.path(), wrong).is_err());
    let mut wrong = seat.request();
    wrong.predecessor = public(19, Algorithm::MlDsa);
    assert!(enroll(seat.home.path(), wrong).is_err());
    let mut wrong = seat.request();
    wrong.replicas = 1;
    assert!(enroll(seat.home.path(), wrong).is_err());
    assert!(!is_commissioned(&seat.root())?);

    let key = enroll(seat.home.path(), seat.request())?;
    assert!(is_mldsa(&key));
    assert_ne!(key, seat.execution());
    let custody = seat.root().open_child(CUSTODY)?;
    let literal = custody.read(NODE_KEY, 16 * 1024)?;
    let literal = std::str::from_utf8(&literal).unwrap();
    assert!(literal.ends_with('\n'));
    let private: ExposedPrivateKey = literal.trim_end().parse().unwrap();
    assert_eq!(KeyPair::try_from(private.0).unwrap().public_key(), &key);
    assert_eq!(decode::<PublicKey>(&custody.read(FRESH_KEY, 8192)?)?, key);
    assert!(seat.root().open_child_optional("beacon-custody")?.is_none());
    #[cfg(unix)]
    for path in [NODE_KEY, SEED, FRESH_KEY, LOCAL_TAIRA] {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(custody.path().join(path))?
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600, "{path}");
    }
    // A second request would replace keys that may already be public.
    assert!(refusal(enroll(seat.home.path(), seat.request())).contains("already holds"));
    Ok(())
}

#[test]
fn profiles_cannot_be_mixed_in_one_directory() -> io::Result<()> {
    let (seat, key) = Seat::enrolled();
    let root = seat.root();
    let custody = root.open_child(CUSTODY)?;
    let (local, predecessor) = load(&root, &custody)?;
    assert_eq!(
        (local.validator.clone(), predecessor),
        (key, Some(seat.predecessor.clone()))
    );
    assert!(load_enrollment(&root, &custody)?.1);
    assert!(super::super::super::enroll(seat.home.path(), local.clone(), false).is_err());
    assert!(history(seat.home.path()).is_err());
    let staged = root.create_child("taira-history")?;
    assert_eq!(
        history(seat.home.path())?.unwrap().identity()?,
        staged.identity()?
    );
    root.write_atomic("pins.norito", &[1], PublishMode::CreateNew)?;
    assert!(load_enrollment(&root, &custody).is_err());
    assert!(seat.start(&seat.predecessor).is_err());
    Ok(())
}

#[test]
fn each_enrolled_key_selects_its_own_role_across_restarts() -> io::Result<()> {
    let (seat, key) = Seat::enrolled();
    // From enrollment through H: restarts keep the predecessor key and no PQ role.
    assert!(seat.start(&seat.predecessor)?.is_none());
    assert!(refusal(seat.start(&key)).contains("not commissioned"));
    seat.stage_archive();
    seat.pin(LAST_PREDECESSOR, &seat.assignment(&key));
    assert!(seat.start(&seat.predecessor)?.is_none());
    // After H: every restart selects the PQ role again.
    for _ in 0..2 {
        let chosen = seat.start(&key)?.expect("the enrolled successor");
        assert_eq!(chosen.key, key);
        assert_eq!(chosen.last_predecessor, LAST_PREDECESSOR);
        let _ = chosen.runtime();
    }
    assert!(refusal(seat.start(&public(18, Algorithm::BlsNormal))).contains("enrolled keys"));
    assert!(refusal(seat.start(&public(18, Algorithm::MlDsa))).contains("enrolled keys"));
    Ok(())
}

#[test]
fn a_foreign_genesis_stops_either_key() {
    let (seat, key) = Seat::commissioned();
    let other = public(14, Algorithm::Ed25519);
    for key in [&seat.predecessor, &key] {
        for (chain, authority) in [("other", &seat.authority), (TAIRA_CHAIN_ID_V1, &other)] {
            let node = Node {
                network: original(),
                chain,
                authority,
                key,
                validator: true,
            };
            assert!(refusal(seat.start_as(&node)).contains("another genesis"));
        }
    }
}

#[test]
fn a_partial_enrollment_stops_either_key() {
    for missing in [
        "custody/execution.seed",
        "custody/validator.key",
        "custody/taira-local.norito",
        "custody/intent",
        "export/enrollment.norito",
        "export/archive",
        "export/sessions",
        "replicas/2",
        "replicas",
        "export",
        "custody",
    ] {
        let (seat, key) = Seat::commissioned();
        let path = seat.home.path().join(ROOT).join(missing);
        if path.is_dir() {
            std::fs::remove_dir_all(&path).unwrap();
        } else {
            std::fs::remove_file(&path).unwrap();
        }
        assert!(seat.start(&seat.predecessor).is_err(), "{missing}");
        assert!(seat.start(&key).is_err(), "{missing}");
    }
    let (seat, key) = Seat::commissioned();
    let custody = seat.root().open_child(CUSTODY).unwrap();
    custody
        .write_atomic(LOCAL_TAIRA, b"torn", PublishMode::Replace)
        .unwrap();
    assert!(seat.start(&seat.predecessor).is_err());
    assert!(seat.start(&key).is_err());
}

#[test]
fn the_successor_key_requires_its_history_boundary_and_assignment() -> io::Result<()> {
    let (seat, key) = Seat::commissioned();
    let good = seat.assignment(&key);
    // The encoding boundary must precede the voting change.
    seat.pin(3, &good);
    assert!(refusal(seat.start(&key)).contains("do not assign"));
    let mut moved = good.clone();
    moved.0.swap(1, 2);
    seat.pin(LAST_PREDECESSOR, &moved);
    assert!(refusal(seat.start(&key)).contains("do not assign"));
    let mut absent = good.clone();
    absent.0[2] = public(3, Algorithm::MlDsa);
    absent.1[2].0 = public(33, Algorithm::MlDsa);
    seat.pin(LAST_PREDECESSOR, &absent);
    assert!(refusal(seat.start(&key)).contains("do not assign"));
    // A later boundary can assign the seat.
    let plan = Plan::from([(36_000, vec![seat.execution()])]);
    seat.root().write_atomic(
        TRANSITIONS,
        &encode(&plan, 1 << 20)?,
        PublishMode::CreateNew,
    )?;
    assert!(seat.start(&key)?.is_some());
    seat.pin(LAST_PREDECESSOR, &good);
    assert!(seat.start(&key)?.is_some());

    let history = seat.home.path().join(ROOT).join("taira-history");
    std::fs::remove_dir(&history)?;
    assert!(refusal(seat.start(&key)).contains("do not assign"));
    std::fs::remove_file(seat.home.path().join(ROOT).join("taira-encoding.norito"))?;
    assert!(refusal(seat.start(&key)).contains("encoding boundary"));
    // The seat can still be restarted with the key that it votes with through H.
    assert!(seat.start(&seat.predecessor)?.is_none());
    Ok(())
}

#[test]
fn a_generated_key_is_registered_once_and_the_predecessor_stays_installed() -> io::Result<()> {
    let (seat, key) = Seat::commissioned();
    let store = seat.predecessor_records();
    let chosen = seat.start(&key)?.unwrap();
    assert!(seat.marked());
    assert_eq!(
        chosen.admit_fresh_key(&store, LAST_PREDECESSOR, false)?,
        FreshKey::Registered
    );
    assert!(!seat.marked());
    assert_eq!(generated(&store, &key), Some(true));
    assert_eq!(generated(&store, &seat.predecessor), Some(true));
    let entries = store.log()?.len();
    // Every later start finds no marker and claims nothing.
    let chosen = seat.start(&key)?.unwrap();
    assert_eq!(
        chosen.admit_fresh_key(&seat.records(), LAST_PREDECESSOR + 9, false)?,
        FreshKey::Unmarked
    );
    assert_eq!(store.log()?.len(), entries);
    Ok(())
}

#[test]
fn an_interrupted_registration_is_completed_without_a_second_claim() -> io::Result<()> {
    let (seat, key) = Seat::commissioned();
    let store = seat.predecessor_records();
    register_generated_key(&store, &core_key(&key).unwrap())?;
    let entries = store.log()?.len();
    let chosen = seat.start(&key)?.unwrap();
    assert_eq!(
        chosen.admit_fresh_key(&store, LAST_PREDECESSOR, false)?,
        FreshKey::Registered
    );
    assert!(!seat.marked());
    assert_eq!(store.log()?.len(), entries);
    Ok(())
}

#[test]
fn a_key_that_may_have_signed_must_anchor() -> io::Result<()> {
    // A declared restoration, a tip past the voting change, and a key that already
    // started or was imported: none may claim an unused key.
    for (tip, restored, earlier) in [
        (LAST_PREDECESSOR, true, None),
        (LAST_PREDECESSOR + 1, false, None),
        (LAST_PREDECESSOR, false, Some(false)),
        (LAST_PREDECESSOR, false, Some(true)),
    ] {
        let (seat, key) = Seat::commissioned();
        let store = seat.predecessor_records();
        let raw = core_key(&key).unwrap();
        let store_id = store.store_id()?.unwrap();
        match earlier {
            None => {}
            Some(true) => store.append_log(&LogEntry::Instance {
                instance: Default::default(),
                key: raw,
                store_id,
            })?,
            Some(false) => store.append_log(&LogEntry::Key {
                key: raw,
                generated: false,
                store_id,
            })?,
        }
        let entries = store.log()?.len();
        let chosen = seat.start(&key)?.unwrap();
        assert_eq!(
            chosen.admit_fresh_key(&store, tip, restored)?,
            FreshKey::MustAnchor
        );
        assert!(!seat.marked());
        assert_ne!(generated(&store, &key), Some(true));
        assert_eq!(store.log()?.len(), entries);
    }
    Ok(())
}

#[test]
fn a_lost_log_or_a_foreign_marker_stops_the_seat() -> io::Result<()> {
    let (seat, key) = Seat::commissioned();
    let chosen = seat.start(&key)?.unwrap();
    let empty = seat.records();
    assert!(refusal(chosen.admit_fresh_key(&empty, LAST_PREDECESSOR, false)).contains("missing"));
    assert!(seat.marked());
    let store = seat.predecessor_records();
    seat.root().open_child(CUSTODY)?.write_atomic(
        FRESH_KEY,
        &encode(&public(19, Algorithm::MlDsa), 8192)?,
        PublishMode::Replace,
    )?;
    assert!(refusal(chosen.admit_fresh_key(&store, LAST_PREDECESSOR, false)).contains("another"));
    assert_eq!(generated(&store, &key), None);
    Ok(())
}

#[test]
fn only_a_release_build_states_its_manifest() -> io::Result<()> {
    let build = |commit| {
        CompiledBuildMetadata::from_compiled_parts(
            "2.0.0",
            Some(commit),
            None,
            None,
            Some("default"),
            Some("x86_64-unknown-linux-gnu"),
        )
    };
    let commit = "5434cdcc41f42add4abc789d9b3a31c7611605e0";
    let status: iroha_torii_shared::status::BuildStatus = decode(&build_manifest(build(commit))?)?;
    assert_eq!(status.git_commit_sha, commit);
    assert_eq!(status.target_triple, "x86_64-unknown-linux-gnu");
    assert!(refusal(build_manifest(build("local-fast-build"))).contains("development build"));
    assert!(refusal(build_manifest(build("5434cdcc"))).contains("no valid build identity"));
    Ok(())
}

#[test]
fn remaining_boundaries_are_counted_up_to_the_first_gap() -> io::Result<()> {
    let plan = |heights: &[u64]| heights.iter().map(|height| (*height, Vec::new())).collect();
    let full: Plan = plan(&[32_400, 36_000, 39_600, 46_800]);
    for (height, left, missing) in [
        (1, 0, 3_600),
        (32_400, 3, 43_200),
        (32_401, 2, 43_200),
        (39_600, 1, 43_200),
        (39_601, 0, 43_200),
        (43_201, 1, 50_400),
    ] {
        assert_eq!(
            execution_boundaries(&full, height)?,
            format!("boundaries-left={left} first-missing={missing} entries=4")
        );
    }
    assert!(execution_boundaries(&full, 0).is_err());
    assert!(execution_boundaries(&full, u64::MAX).is_err());
    Ok(())
}
