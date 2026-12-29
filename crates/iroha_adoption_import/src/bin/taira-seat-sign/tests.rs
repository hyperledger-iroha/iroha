//! All keys here come from fixed seeds, and all requests are synthetic.
use std::{fmt::Write as _, path::PathBuf};

use iroha_crypto::ExposedPrivateKey;

use super::*;

const PURPOSES: [&str; 4] = ["runtime", "release", "migration", "successor"];

fn record(fields: &[&[u8]]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for field in fields {
        let length = field.len();
        assert!(length < 1 << 14);
        if length < 128 {
            bytes.push(length as u8);
        } else {
            bytes.extend([(length % 128) as u8 | 0x80, (length >> 7) as u8]);
        }
        bytes.extend_from_slice(field);
    }
    bytes
}

/// A request with the real frame and only the fields that this program reads.
fn message_for(name: &str, network: &[u8]) -> Vec<u8> {
    let Purpose {
        domain,
        chain,
        object,
        cut,
    } = purpose(name).unwrap();
    let height = 22_600_u64.to_le_bytes();
    let payload = match cut {
        Some(1) => record(&[&record(&[network, &height, &[7; 32]]), &[1; 200]]),
        Some(_) => record(&[
            &record(&[network, &[0; 8], &[1; 32], &height, &[7; 32]]),
            &[1; 200],
        ]),
        None => record(&[network, &[1; 200], &height]),
    };
    let header = header(object, payload.len()).unwrap();
    [
        domain,
        chain.as_bytes(),
        &header,
        &[0; 8],
        &[2],
        payload.as_slice(),
    ]
    .concat()
}

pub(super) fn message(name: &str) -> Vec<u8> {
    message_for(name, &TAIRA_NETWORK_ID_V1)
}

pub(super) fn pin(message: &[u8]) -> String {
    hex::encode(Sha256::digest(message))
}

pub(super) fn key(seed: u8, algorithm: Algorithm) -> (PublicKey, String) {
    let (public, private) = KeyPair::from_seed(vec![seed; 32], algorithm).into_parts();
    (public, ExposedPrivateKey(private).to_string())
}

/// A folder with one synthetic seat configuration.
pub(super) struct Seat(tempfile::TempDir);

impl Seat {
    pub(super) fn new(text: &str) -> Self {
        let seat = Self(tempfile::tempdir().unwrap());
        seat.write("live.toml", text.as_bytes());
        seat
    }

    pub(super) fn path(&self, name: &str) -> PathBuf {
        self.0.path().join(name)
    }

    pub(super) fn write(&self, name: &str, bytes: &[u8]) {
        let _ = std::fs::remove_file(self.path(name));
        publish(&self.path(name), bytes).unwrap();
    }

    pub(super) fn files(&self) -> usize {
        std::fs::read_dir(self.0.path()).unwrap().count()
    }

    fn load(&self, expected: &PublicKey) -> Result<KeyPair> {
        load(&self.path("live.toml"), expected)
    }

    pub(super) fn run(&self, args: &[&str]) -> Result<String> {
        self.run_and_note(args).0
    }

    /// The result, and what this program said before it opened the key.
    pub(super) fn run_and_note(&self, args: &[&str]) -> (Result<String>, String) {
        let args: Vec<_> = args
            .iter()
            .map(|arg| match arg.strip_prefix('@') {
                Some(name) => self.path(name).to_str().unwrap().to_owned(),
                None => (*arg).to_owned(),
            })
            .collect();
        let mut notice = Vec::new();
        let result = run(&args, &mut notice);
        (result, String::from_utf8(notice).unwrap())
    }
}

pub(super) fn config(public: &PublicKey, private: &str) -> String {
    format!(
        "chain = \"x\"\npublic_key = \"{public}\"\nprivate_key = \"{private}\"\n\
         removed_setting = 1\n\n[network]\naddress = \"none\"\n"
    )
}

#[test]
fn a_request_is_signed_only_for_its_own_purpose() {
    for name in PURPOSES {
        let good = message(name);
        check(name, &good, &pin(&good)).unwrap();
        assert!(check(name, &good, &pin(b"other")).is_err());
        for other in PURPOSES.into_iter().filter(|other| *other != name) {
            assert!(check(other, &good, &pin(&good)).is_err());
        }
        let Purpose { domain, chain, .. } = purpose(name).unwrap();
        let start = domain.len() + chain.len();
        // Another domain, frame, type, length or layout.
        for at in [0, start, start + 6, start + 23, start + 39, start + 40] {
            let mut changed = good.clone();
            changed[at] ^= 1;
            assert!(check(name, &changed, &pin(&changed)).is_err(), "{at}");
        }
        for changed in [[&good[..], &[0]].concat(), good[..start + 20].to_vec()] {
            assert!(check(name, &changed, &pin(&changed)).is_err());
        }
        let foreign = message_for(name, &[9; 32]);
        assert!(check(name, &foreign, &pin(&foreign)).is_err());
    }
    let release = message("release");
    assert!(check("consent", &release, &pin(&release)).is_err());
}

#[test]
fn hashes_votes_and_other_messages_are_refused() {
    let consent = b"iroha:taira:original-author-consent-to-supplied-image:v1\0";
    let release = message("release");
    let frame = &release[purpose("release").unwrap().domain.len()..];
    for foreign in [
        // Blocks and transactions are signed as one hash.
        vec![7; 32],
        // Names from votes and the peer handshake, a bare object and an author's consent.
        b"bls-iroha3:npos-sumeragi:v1".to_vec(),
        b"bls-iroha3:permissioned-sumeragi:v1".to_vec(),
        b"iroha:p2p:soranet-transport-certificate:v5|".to_vec(),
        frame.to_vec(),
        [consent.as_slice(), frame].concat(),
        Vec::new(),
    ] {
        for name in PURPOSES {
            assert!(check(name, &foreign, &pin(&foreign)).is_err());
        }
    }
    // The voting suite admits only its own preimages, so it cannot even hash a request.
    assert!(iroha_crypto::bls::consensus::ConsensusDigest::from_preimage(&release).is_none());
}

#[test]
fn the_line_before_signing_names_object_network_cut_and_digest() {
    for name in PURPOSES {
        let message = message(name);
        let mut expected = format!(
            "to sign: object={} network={} ",
            purpose(name).unwrap().object,
            hex::encode(TAIRA_NETWORK_ID_V1)
        );
        if name == "successor" {
            expected.push_str("after_block=22600");
        } else {
            write!(
                expected,
                "last_old_block=22600 hash={}",
                hex::encode([7; 32])
            )
            .unwrap();
        }
        write!(expected, " sha256={}", pin(&message)).unwrap();
        assert_eq!(check(name, &message, &pin(&message)).unwrap(), expected);
    }
}

#[test]
fn a_damaged_record_is_refused() {
    assert_eq!(fields(&record(&[b"a", &[0; 300]])).unwrap().len(), 2);
    for bad in [
        &[5, 1][..],
        &[0x80],
        &[0x80, 0x80, 0x80, 0x80, 1],
        &[0xff, 0xff, 0xff, 0x7f],
    ] {
        assert_eq!(fields(bad).unwrap_err(), NO_OBJECT);
    }
}

#[test]
fn the_nodes_own_reader_finds_the_key_in_every_form_it_accepts() {
    let (public, private) = key(1, Algorithm::BlsNormal);
    let good = config(&public, &private);
    let line = format!("private_key = \"{private}\"\n");
    for text in [
        good.clone(),
        good.replace(&line, &format!("  private_key='{private}'   # note\n")),
        good.replace(&line, &format!("\"private_key\" = \"\"\"{private}\"\"\"\n")),
        good.replace("chain = \"x\"\n", "chain = \"x\"\nlist = [\n[1],\n]\n"),
    ] {
        let pair = Seat::new(&text).load(&public).unwrap();
        assert_eq!(pair.public_key(), &public);
    }
}

#[test]
fn a_configuration_without_the_expected_key_is_refused() {
    let (public, private) = key(1, Algorithm::BlsNormal);
    let (other, foreign) = key(2, Algorithm::BlsNormal);
    let good = config(&public, &private);
    let line = format!("private_key = \"{private}\"\n");
    for (text, reason) in [
        (good.replace(&line, ""), NO_INLINE_KEY),
        (
            good.replace(&line, "private_key = \"8926secret\"\n"),
            NO_KEY,
        ),
        (good.replace(&line, "private_key = 5\n"), NO_KEY),
        (
            good.replace(&line, &format!("[streaming]\n{line}")),
            NO_INLINE_KEY,
        ),
        (good.replace("public_key", "other"), NO_KEY),
        (good.replace(&line, &line.repeat(2)), NO_CONFIG),
        (config(&other, &foreign), OTHER_SEAT),
        (config(&public, &foreign), OTHER_KEY),
    ] {
        assert_eq!(
            Seat::new(&text).load(&public).err(),
            Some(reason),
            "{reason}"
        );
    }
    // The key of an author is no validator key.
    let (author, key) = key(1, Algorithm::Ed25519);
    assert!(Seat::new(&config(&author, &key)).load(&author).is_err());
}

#[test]
fn a_configuration_that_can_take_the_key_from_another_place_is_refused() {
    let (public, private) = key(1, Algorithm::BlsNormal);
    let good = config(&public, &private);
    let line = format!("private_key = \"{private}\"\n");
    for (name, refusal) in ELSEWHERE {
        assert!(refusal.contains(name));
        // Also beside a valid key in this file, and for every kind of value.
        for value in ["\"other\"", "[\"other\"]", "1"] {
            let setting = format!("{name} = {value}\n");
            for text in [format!("{setting}{good}"), good.replace(&line, &setting)] {
                let seat = Seat::new(&text);
                seat.write("other", line.as_bytes());
                assert_eq!(seat.load(&public).err(), Some(refusal));
            }
        }
        // Inside a table the name has another meaning.
        let inside = format!("{good}\n[section]\n{name} = \"other\"\n");
        Seat::new(&inside).load(&public).unwrap();
    }
}

#[test]
fn the_environment_cannot_supply_the_key() {
    // The node's reader for files ignores PRIVATE_KEY, so a key there changes nothing. This
    // runs in a second process, because a test must not change its own environment.
    const MARK: &str = "TAIRA_SEAT_SIGN_TEST_CONFIG";
    let (public, private) = key(1, Algorithm::BlsNormal);
    if let Some(path) = std::env::var_os(MARK) {
        assert_eq!(
            load(Path::new(&path), &public).err(),
            Some(NO_INLINE_KEY),
            "the environment supplied the key"
        );
        return;
    }
    let seat = Seat::new(&format!("public_key = \"{public}\"\n"));
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "tests::the_environment_cannot_supply_the_key"])
        .env(MARK, seat.path("live.toml"))
        .env("PRIVATE_KEY", private)
        .stdout(std::process::Stdio::null())
        .status()
        .unwrap();
    assert!(status.success());
}

#[test]
fn one_run_writes_one_signature_and_nothing_else() {
    let (public, private) = key(1, Algorithm::BlsNormal);
    let name = public.to_string();
    // The complete object, because this program reads all of it before it signs.
    let request = super::cut_tests::choices().signing_bytes().unwrap();
    let digest = pin(&request);
    let seat = Seat::new(&config(&public, &private));
    seat.write("request.bin", &request);
    let call = |purpose: &str, config: &str, output: &str| {
        seat.run(&[purpose, "@request.bin", &digest, &name, config, output])
    };
    assert!(call("runtime", "@live.toml", "@0.sig").is_err());
    assert_eq!(
        call("release", "@absent.toml", "@0.sig").err(),
        Some(NO_CONFIG)
    );
    assert_eq!(seat.files(), 2);
    let said = call("release", "@live.toml", "@0.sig").unwrap();
    assert!(said.contains(&digest) && !said.contains(&private));
    assert_eq!(seat.files(), 3);
    let first = std::fs::read(seat.path("0.sig")).unwrap();
    let signature = Signature::try_from_bytes(&first).unwrap();
    signature.verify(&public, &request).unwrap();
    // A signature never replaces a file.
    assert_eq!(call("release", "@live.toml", "@0.sig").err(), Some(NO_FILE));
    assert_eq!(std::fs::read(seat.path("0.sig")).unwrap(), first);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = |name: &str| {
            let meta = std::fs::metadata(seat.path(name)).unwrap();
            meta.permissions().mode() & 0o777
        };
        assert_eq!(mode("0.sig"), 0o600);
        // A link, or a configuration that others can read, is refused.
        std::os::unix::fs::symlink(seat.path("live.toml"), seat.path("link.toml")).unwrap();
        assert_eq!(
            call("release", "@link.toml", "@1.sig").err(),
            Some(NO_CONFIG)
        );
        let open = std::fs::Permissions::from_mode(0o640);
        std::fs::set_permissions(seat.path("live.toml"), open).unwrap();
        assert_eq!(
            call("release", "@live.toml", "@1.sig").err(),
            Some(OPEN_CONFIG)
        );
    }
}

#[test]
fn the_check_says_ok_or_one_constant_and_writes_nothing() {
    let (public, private) = key(1, Algorithm::BlsNormal);
    let (other, foreign) = key(2, Algorithm::BlsNormal);
    let seat = Seat::new(&config(&public, &private));
    let check = |public: &PublicKey| seat.run(&["check", &public.to_string(), "@live.toml"]);
    assert_eq!(check(&public).unwrap(), "OK");
    assert_eq!(check(&other).err(), Some(OTHER_SEAT));
    assert_eq!(
        seat.run(&["check", "none", "@live.toml"]).err(),
        Some("invalid validator key")
    );
    assert_eq!(seat.files(), 1);
    seat.write("live.toml", config(&public, &foreign).as_bytes());
    assert_eq!(check(&public).err(), Some(OTHER_KEY));
    assert_eq!(seat.run(&["check"]).err(), Some(USAGE));
}
