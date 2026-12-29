//! The keys come from fixed seeds. All files are in the temporary folder of one test.
use iroha_adoption_import::{
    predecessor::predecessor_i105,
    retired_ed25519_id,
    taira_cut::transactions::{check, text},
};
use iroha_crypto::{KeyPair, Signature};
use iroha_fs::PrivateDirectory;
use std::{fs, path::PathBuf};
use tempfile::TempDir;

use super::*;

const COMMIT: &str = "1111111111111111111111111111111111111111";
const ASSET: &str = "6TEAJqbb8oEPmLncoNiMRbLEK6tw";
const NOW: u64 = 1_800_000_000_000;

fn keys(seed: u8) -> KeyPair {
    KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519)
}

fn address(keys: &KeyPair, prefix: u16) -> String {
    AccountId::new(keys.public_key().clone())
        .to_i105_for_discriminant(prefix)
        .unwrap()
}

/// A private folder of this test, and the text of a path in it.
struct Home {
    _dir: TempDir,
    path: PathBuf,
}

impl Home {
    fn new() -> Self {
        let mut builder = tempfile::Builder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            builder.permissions(fs::Permissions::from_mode(0o700));
        }
        let dir = builder.prefix("taira-cut-transactions-").tempdir().unwrap();
        let path = dir.path().canonicalize().unwrap();
        Self { _dir: dir, path }
    }

    fn at(&self, name: &str) -> String {
        self.path.join(name).to_str().unwrap().to_owned()
    }

    /// The seven values of `build` for the synthetic account.
    fn order(&self, name: &str) -> [String; 7] {
        [
            COMMIT.to_owned(),
            keys(7).public_key().to_string(),
            address(&keys(7), ADDRESS_PREFIX),
            ASSET.to_owned(),
            "0.01".to_owned(),
            "24".to_owned(),
            self.at(name),
        ]
    }

    /// Sign both files and write the signatures into a new folder with this name.
    fn sign(&self, name: &str, keys: &KeyPair, from: &[String; 2]) -> [String; 2] {
        let [one, two] = from.each_ref().map(|path| {
            Signature::new(keys.private_key(), &fs::read(path).unwrap())
                .payload()
                .to_vec()
        });
        files::publish(&self.path.join(name), &[("1.sig", &one), ("2.sig", &two)]).unwrap();
        ["1.sig", "2.sig"].map(|file| self.at(&format!("{name}/{file}")))
    }
}

fn step(name: &str, values: &[String]) -> Result<Vec<String>> {
    let mut args = vec![name];
    args.extend(values.iter().map(String::as_str));
    run(&args, NOW)
}

fn refused(name: &str, values: &[String], reason: &str) {
    let error = step(name, values).unwrap_err().to_string();
    assert!(error.contains(reason), "{reason}: {error}");
}

#[test]
fn a_pair_goes_from_the_order_to_the_two_files_of_the_run() {
    let home = Home::new();
    let built = step("build", &home.order("pair")).unwrap();
    let folder = PrivateDirectory::open(home.path.join("pair")).unwrap();
    assert_eq!(folder.entries(9).unwrap().len(), 5);
    let printed = fs::read_to_string(home.path.join("pair").join(TEXT)).unwrap();
    assert_eq!(printed, built.join("\n") + "\n");
    for position in [Position::First, Position::Second] {
        assert!(printed.contains(&text(position, COMMIT)), "{printed}");
    }

    let key = keys(7).public_key().to_string();
    let shown = step("show", &[home.at("pair"), key.clone()]).unwrap();
    assert_eq!(shown, built);

    let messages = MESSAGES.map(|name| home.at(&format!("pair/{name}")));
    for message in &messages {
        let bytes = fs::read(message).unwrap();
        assert_eq!(bytes.len(), 32);
        assert!(printed.contains(&hex::encode(bytes)), "{printed}");
    }
    let [one, two] = home.sign("signatures", &keys(7), &messages);
    let args = [home.at("pair"), one, two, key, home.at("signed")];
    let lines = step("finish", &args).unwrap();
    let [first, second] =
        TRANSACTION_FILES.map(|name| fs::read(home.path.join("signed").join(name)).unwrap());
    let [first, second] = check([&first, &second], COMMIT).unwrap();
    assert_eq!(
        (first.created_ms, first.expires_ms),
        (NOW, NOW + 86_400_000)
    );
    let mut expected = first.lines(Position::First);
    expected.extend(second.lines(Position::Second));
    assert_eq!(lines, expected);
    // Nothing is overwritten.
    assert!(step("finish", &args).is_err());
    assert!(step("build", &home.order("pair")).is_err());
}

#[test]
fn an_order_that_cannot_work_writes_nothing() {
    let home = Home::new();
    let good = home.order("pair");
    let own = keys(7);
    let (_, raw) = own.public_key().to_bytes();
    let raw: &[u8; 32] = raw.try_into().unwrap();
    let old = predecessor_i105(&retired_ed25519_id(raw), ADDRESS_PREFIX);
    let other_kind = KeyPair::from_seed(vec![7; 32], Algorithm::BlsNormal);
    let cases = [
        (0, "1".repeat(39), "release commit"),
        (0, "A".repeat(40), "release commit"),
        (1, good[1].to_lowercase(), "PUBLIC_KEY"),
        (1, format!("ed25519:{}", good[1]), "PUBLIC_KEY"),
        (1, other_kind.public_key().to_string(), "PUBLIC_KEY"),
        (1, keys(8).public_key().to_string(), "ACCOUNT"),
        (2, old, "ACCOUNT"),
        (2, address(&own, 753), "ACCOUNT"),
        (2, address(&keys(8), ADDRESS_PREFIX), "ACCOUNT"),
        (3, "xor".to_owned(), "FEE_ASSET"),
        (4, "0".to_owned(), "fee limit is zero"),
        (4, "-1".to_owned(), "MOST_FEE"),
        (5, "0".to_owned(), "1 to 24 hours"),
        (5, "25".to_owned(), "1 to 24 hours"),
        (5, "1.5".to_owned(), "HOURS"),
    ];
    for (place, value, reason) in cases {
        let mut values = good.clone();
        values[place] = value;
        refused("build", &values, reason);
        assert!(!home.path.join("pair").exists(), "{reason}");
    }
    refused("build", &good[..6], "usage");
    // There is no place for a network.
    let more = [good.as_slice(), &["2536F596".to_owned()]].concat();
    refused("build", &more, "usage");
    step("build", &good).unwrap();
}

#[test]
fn a_changed_file_or_a_wrong_signature_writes_nothing() {
    let home = Home::new();
    step("build", &home.order("pair")).unwrap();
    let key = keys(7).public_key().to_string();
    let other = keys(8).public_key().to_string();
    let show = [home.at("pair"), key.clone()];
    step("show", &show).unwrap();
    refused(
        "show",
        &[home.at("pair"), other.clone()],
        "account of the pair",
    );

    let messages = MESSAGES.map(|name| home.at(&format!("pair/{name}")));
    let [one, two] = home.sign("right", &keys(7), &messages);
    let [foreign, _] = home.sign("foreign", &keys(8), &messages);
    let finish = |first: &String, second: &String, key: &String| {
        [
            home.at("pair"),
            first.clone(),
            second.clone(),
            key.clone(),
            home.at("signed"),
        ]
    };
    for (args, reason) in [
        (finish(&two, &one, &key), "no valid signature"),
        (finish(&foreign, &two, &key), "no valid signature"),
        (finish(&foreign, &two, &other), "account of the pair"),
        (finish(&messages[0], &two, &key), "64 bytes"),
    ] {
        refused("finish", &args, reason);
        assert!(!home.path.join("signed").exists(), "{reason}");
    }

    // Each file in its turn: one changed byte, then the old bytes again.
    let good = finish(&one, &two, &key);
    for name in PAYLOADS.iter().chain(&MESSAGES) {
        let path = home.path.join("pair").join(name);
        let old = fs::read(&path).unwrap();
        let mut changed = old.clone();
        *changed.last_mut().unwrap() ^= 1;
        fs::write(&path, &changed).unwrap();
        assert!(step("show", &show).is_err(), "{name}");
        assert!(step("finish", &good).is_err(), "{name}");
        assert!(!home.path.join("signed").exists(), "{name}");
        fs::write(&path, &old).unwrap();
    }
    step("finish", &good).unwrap();
}
