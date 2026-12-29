//! The old release's template through the whole command and through the node's own parser.

use super::{
    super::super::policy_sections::{Renewal, describe},
    template::{
        CUSTODY, FAUCET, ONBOARDING, OPERATOR, SIGNER, account, address_table, all_accounts, pair,
        policy_text, private, renewed_text, replace_once, seat_text,
    },
    *,
};
use std::cell::RefCell;
use tempfile::TempDir;

/// The settings of the template that differ after the command, as the report names them.
const CHANGES: &str = "removed genesis.file
changed gov.bond_escrow_account
changed gov.citizenship_escrow_account
changed gov.slash_receiver_account
changed gov.sorafs_pin_fee_treasury_account
changed gov.sorafs_telemetry.submitters[]
changed gov.viral_escrow_account
changed gov.viral_incentive_pool_account
removed network.max_frame_bytes
removed network.max_frame_bytes_block_sync
removed network.max_frame_bytes_tx_gossip
changed network.soranet_vpn.operator_account_id
changed nexus.staking.slash_sink_account_id
changed nexus.staking.stake_escrow_account_id
changed soracloud_runtime.submission.fee_program_id
changed soracloud_runtime.submission.signer.authority
changed torii.account_onboarding.authority
changed torii.account_onboarding.fee_sponsor_program_id
changed torii.faucet.authority
";

const FRAME_LIMITS: &str = "max_frame_bytes = 23068700\nmax_frame_bytes_block_sync = 23068672\n\
                            max_frame_bytes_tx_gossip = 13631488\n";

/// The finished file, made here by plain replacements.
fn finished() -> String {
    let seat = seat_text();
    let (head, rest) = seat.split_once("[nexus]\nlane_count = 8\n").unwrap();
    let (storage, _) = rest.split_once("[nexus.registry]").unwrap();
    let text = renewed_text(&format!("{head}{}{storage}", policy_text()));
    let text = replace_once(&text, FRAME_LIMITS, "");
    replace_once(&text, "file = \"/srv/genesis.nrt\"\n", "")
}

/// No text of the command repeats an account or a key.
fn without_values(text: String) -> String {
    let keys = [FAUCET, SIGNER].map(|seed| private(&pair(seed, Algorithm::Ed25519)));
    for value in all_accounts().concat().into_iter().chain(keys) {
        assert!(!text.contains(&value), "{text}");
    }
    text
}

/// The files of one seat, before any run, and a folder for the copies. The name of the copy ends
/// with `.old`.
struct Files {
    home: TempDir,
    copies: TempDir,
    request: Request,
}

impl Files {
    fn new() -> Self {
        let [home, copies] = [(); 2].map(|()| tempfile::tempdir().unwrap());
        let path = |name: &str| home.path().join(name);
        let request = Request {
            policy: path("policy.toml"),
            backup: copies.path().join("live.toml.old"),
            addresses: Some(path("addresses.tsv")),
            sections: None,
            config: path("live.toml"),
        };
        let files = Self {
            home,
            copies,
            request,
        };
        files.write("policy.toml", &policy_text());
        files.write("addresses.tsv", &address_table());
        files.write("live.toml", &seat_text());
        files
    }

    fn write(&self, name: &str, text: &str) {
        let path = self.home.path().join(name);
        fs::write(&path, text).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
        }
    }

    fn read(&self, name: &str) -> Option<String> {
        let folder = if name.ends_with(".old") {
            &self.copies
        } else {
            &self.home
        };
        fs::read_to_string(folder.path().join(name)).ok()
    }

    /// The work of the command, with this check.
    fn run_with(&self, check: impl Fn(&toml::Table) -> io::Result<()>) -> Result<String, String> {
        edit_with(
            &self.request,
            &Cell::new(Backup::NotChecked),
            |_| Ok(()),
            iroha_fs::sync_file,
            check,
        )
        .map(without_values)
        .map_err(|stopped| without_values(stopped.to_string()))
    }

    /// The template names its folders for lane manifests by a relative path, and they are not
    /// there. So most tests leave that part of the check out.
    fn run(&self) -> Result<String, String> {
        self.run_with(|table| check_finished(&self.request.config, table))
    }

    /// The work of the command with everything that it checks, and what it says of the folders.
    fn run_whole(&self) -> Result<(String, Vec<String>), String> {
        let said = RefCell::new(Vec::new());
        let report = self.run_with(|table| {
            said.borrow_mut().extend(check(&self.request, table)?);
            Ok(())
        })?;
        Ok((report, said.take()))
    }

    fn report(&self, genesis_file: &str, file: &str, backup: &str, changes: &str) -> String {
        let digest = |name| hex::encode(Sha256::digest(self.read(name).unwrap()));
        format!(
            "seat-config v1\npolicy-sha256 {}\ntables gov nexus\ngenesis.file {genesis_file}\n\
             file {file}\nbackup {backup}\naddresses-sha256 {}\n{changes}",
            digest("policy.toml"),
            digest("addresses.tsv")
        )
    }
}

/// The manifests of the governed lanes of the template, in the form of the old release.
fn write_manifests(folder: &Path) {
    let owners = [
        account(ONBOARDING),
        account(FAUCET),
        account(SIGNER),
        OPERATOR.map(str::to_owned),
    ];
    let validators: Vec<_> = owners
        .iter()
        .zip(60_u8..)
        .map(|([old, _], seed)| {
            let peer = pair(seed, Algorithm::BlsNormal).public_key().clone();
            format!(r#"{{"validator":"{old}","peer_id":"{peer}"}}"#)
        })
        .collect();
    fs::create_dir(folder).unwrap();
    for lane in ["dpn", "is2", "cbsi", "is"] {
        let text = format!(
            r#"{{"lane":"{lane}","governance":"parliament","version":1,"quorum":3,"validators":[{}]}}"#,
            validators.join(",")
        );
        fs::write(folder.join(format!("{lane}.manifest.json")), text).unwrap();
    }
}

/// A file of the template with these folders for lane manifests: that of the manifests and that
/// of the cache.
fn naming(text: &str, folders: [&Path; 2]) -> String {
    ["manifest_directory", "cache_directory"]
        .into_iter()
        .zip(folders)
        .fold(text.to_owned(), |text, (name, folder)| {
            replace_once(
                &text,
                &format!("{name} = \"configs/soranexus/taira/manifests\""),
                &format!("{name} = \"{}\"", folder.display()),
            )
        })
}

/// What the last check says of the finished file with one change.
fn refusal(from: &str, to: &str) -> String {
    let table = parse(&replace_once(&finished(), from, to)).unwrap();
    let refused = check_finished(Path::new("live.toml"), &table);
    without_values(refused.expect_err(to).to_string())
}

#[test]
fn a_file_of_the_old_release_starts_after_one_run_and_stays_as_it_is_after_the_next() {
    let files = Files::new();
    assert_eq!(
        files.run().unwrap(),
        files.report("removed", "replaced", "made", CHANGES)
    );
    assert_eq!(files.read("live.toml").unwrap(), finished());
    assert_eq!(files.read("live.toml.old").unwrap(), seat_text());
    assert_eq!(
        files.run().unwrap(),
        files.report("absent", "unchanged", "found", "")
    );
    assert_eq!(files.read("live.toml").unwrap(), finished());

    // A policy file in the new form gives the same file.
    let new = Files::new();
    new.write("policy.toml", &renewed_text(&policy_text()));
    new.run().unwrap();
    assert_eq!(new.read("live.toml").unwrap(), finished());
}

#[test]
fn a_policy_file_that_names_an_old_folder_stops_the_run_before_anything_is_written() {
    let mut files = Files::new();
    let home = files.home.path().to_owned();
    let [old, new] = ["manifests", "renewed"].map(|name| home.join(name));
    write_manifests(&old);
    let seat = naming(&seat_text(), [&old; 2]);
    files.write("live.toml", &seat);
    let renewal = Renewal {
        addresses: Some(Addresses::read(&home.join("addresses.tsv")).unwrap()),
        manifests: Some(&new),
        ..Renewal::default()
    };
    let (sections, _) = describe(&files.request.config, None, "test build", &renewal).unwrap();
    files.write("sections", &sections);
    files.request.sections = Some(home.join("sections"));

    // The template has one folder in both settings, and it is easy to change only one of them.
    for (name, folders) in [
        ("manifest_directory", [&old, &new]),
        ("cache_directory", [&new, &old]),
    ] {
        let folders = folders.map(PathBuf::as_path);
        files.write("policy.toml", &naming(&policy_text(), folders));
        assert_eq!(
            files.run_whole().unwrap_err(),
            format!(
                "Seat configuration refused (nexus.registry.{name}: a lane manifest there has an address of the old release; this setting must name the new folder, so correct policy.toml). This command did not change the seat's file"
            )
        );
        assert_eq!(files.read("live.toml").unwrap(), seat);
        assert_eq!(files.read("live.toml.old"), None);
    }

    files.write("policy.toml", &naming(&policy_text(), [&new; 2]));
    let (report, said) = files.run_whole().unwrap();
    for lines in [
        "\nfile replaced\nbackup made\n",
        "\nchanged nexus.registry.cache_directory\nchanged nexus.registry.manifest_directory\n",
    ] {
        assert!(report.contains(lines), "{report}");
    }
    assert_eq!(said.len(), 2);
    without_values(said.concat());
    let expected = naming(&finished(), [&new; 2]);
    assert_eq!(files.read("live.toml").unwrap(), expected);
    let (report, again) = files.run_whole().unwrap();
    assert!(
        report.contains("\nfile unchanged\nbackup found\n"),
        "{report}"
    );
    assert_eq!(again, said);
}

/// Nothing refuses these, so the report must name them.
#[test]
fn an_unknown_new_address_and_files_that_nobody_converts_are_in_the_report() {
    let files = Files::new();
    let [_, stranger] = account(77);
    let seat = replace_once(&seat_text(), &account(FAUCET)[0], &stranger);
    files.write("live.toml", &seat);
    let compliance = "\n[nexus.compliance]\nenabled = true\npolicy_dir = \"/srv/compliance\"\n";
    files.write("policy.toml", &(policy_text() + compliance));
    let report = files.run_with(|_| Ok(())).unwrap();
    let end = "\nnot-in-table torii.faucet.authority\nnot-converted nexus.compliance.policy_dir\n";
    assert!(report.ends_with(end), "{report}");
    assert!(!report.contains(&stranger), "{report}");
}

#[test]
fn without_the_table_the_run_stops_before_the_backup_and_names_the_settings() {
    let mut files = Files::new();
    files.request.addresses = None;
    let refused = files.run().unwrap_err();
    let names: Vec<_> = CHANGES
        .lines()
        .filter_map(|line| line.strip_prefix("changed "))
        .collect();
    let reason = format!(
        "(accounts are in the form of the old release; name the converter's table with --addresses: {})",
        names.join(", ")
    );
    assert!(refused.contains(&reason), "{refused}");
    assert_eq!(files.read("live.toml").unwrap(), seat_text());
    assert_eq!(files.read("live.toml.old"), None);
}

/// The names of the key files in the template exist on no machine of a developer.
#[test]
fn a_finished_file_needs_no_table_and_no_key_file() {
    let text = finished();
    assert_eq!(*accounts::renewed(&text, None).unwrap(), text);
    assert_eq!(text.matches("private_key_file = \"/").count(), 5);
    check_finished(Path::new("live.toml"), &parse(&text).unwrap()).unwrap();
    let request = ConfigFileRequest {
        access: ConfigFileAccess::Private,
        maximum: 1,
    };
    let files = Placeholders(BTreeMap::new());
    let refused = files.read(Path::new("/run/secrets/key"), request);
    assert_eq!(refused.unwrap_err().to_string(), "no key file is opened");
}

#[test]
fn an_authority_of_another_kind_or_another_key_is_refused_by_name() {
    let kind = "is no one-key account in the form of this release";
    let [old, new] = account(FAUCET);
    for wrong in ["x", &old, &account(CUSTODY)[1]] {
        assert_eq!(
            refusal(&new, wrong),
            format!("torii.faucet.authority {kind}")
        );
    }
    let [_, onboarding] = account(ONBOARDING);
    assert_eq!(
        refusal(&onboarding, &account(CUSTODY)[1]),
        format!("torii.account_onboarding.authority {kind}")
    );
    // The key of this signer is in the file, so the node compares them.
    let signer = refusal(&account(SIGNER)[1], &new);
    assert!(
        signer.contains("soracloud_runtime.submission.signer.authority"),
        "{signer}"
    );
    let operator = format!("operator_account_id = \"{}\"\n", OPERATOR[1]);
    let key = private(&pair(FAUCET, Algorithm::Ed25519));
    let with_key = |account: &str| {
        format!("operator_account_id = \"{account}\"\noperator_private_key = \"{key}\"\n")
    };
    assert_eq!(
        refusal(&operator, &with_key(OPERATOR[1])),
        "network.soranet_vpn.operator_account_id does not belong to the private key beside it"
    );
    let own = replace_once(&finished(), &operator, &with_key(&new));
    check_accounts(&parse(&own).unwrap()).unwrap();
}

#[test]
fn an_account_that_only_torii_would_refuse_is_refused_here() {
    let [old, new] = account(FAUCET);
    let key = private(&pair(FAUCET, Algorithm::Ed25519));
    let check = |enabled: bool, signer: &str, alias: &str| {
        let text = format!(
            "[torii.iso_bridge]\nenabled = {enabled}\n[torii.iso_bridge.signer]\n\
             account_id = \"{signer}\"\nprivate_key = \"{key}\"\n\
             [[torii.iso_bridge.account_aliases]]\naccount_id = \"{alias}\"\n"
        );
        check_accounts(&parse(&text).unwrap()).map_err(|error| without_values(error.to_string()))
    };
    assert_eq!(check(true, &new, &account(CUSTODY)[1]), Ok(()));
    assert_eq!(check(false, &old, &old), Ok(()));
    assert_eq!(
        check(true, OPERATOR[1], &new).unwrap_err(),
        "torii.iso_bridge.signer.account_id does not belong to the private key beside it"
    );
    assert_eq!(
        check(true, &new, &old).unwrap_err(),
        "torii.iso_bridge.account_aliases[].account_id is no account in the form of this release"
    );
}

#[test]
fn a_file_with_which_this_release_does_not_start_is_refused_without_a_value() {
    let limits = format!("[network]\n{FRAME_LIMITS}");
    assert_eq!(
        refusal("[network]\n", &limits),
        "network.max_frame_bytes is too small for the messages of this release; see the other max_frame_bytes settings too"
    );
    assert_eq!(
        refusal("pop_hex = \"8515da75", "pop_hex = \"8515da76"),
        "trusted_peers_pop has a wrong proof for this seat's own key"
    );
    for name in ["extends", "profile", "data_dir"] {
        assert_eq!(
            refusal("chain = ", &format!("{name} = \"x\"\nchain = ")),
            format!("{name} is set, so the file does not hold everything")
        );
    }
    // The parser refuses these two before the launcher can.
    let guest = "guest_image_max_bytes = 1677721600\n";
    assert_eq!(
        refusal(
            guest,
            &format!("portable_vm_uid = 70000\nportable_vm_gid = 70000\n{guest}")
        ),
        "the node of this release refuses the finished file: it names soracloud_runtime.inrou.portable_vm_gid, soracloud_runtime.inrou.portable_vm_uid; its --check-config says why"
    );
    assert!(
        refusal(
            "local_budget_bytes = 4294967296",
            "local_budget_bytes = 4294967297"
        )
        .contains("Nexus storage budget")
    );
    // The node's own words for these can hold a value, so only names are repeated.
    let key = private(&pair(FAUCET, Algorithm::Ed25519));
    for (from, to, name) in [
        (
            "[torii]\n",
            "[torii]\ncolour = 1\n".to_owned(),
            "torii.colour",
        ),
        (
            "[torii.account_onboarding]\n",
            format!("[torii.account_onboarding]\nprivate_key = \"{key}\"\n"),
            "torii.account_onboarding.private_key",
        ),
        (
            "pow_scrypt_log_n = 13",
            "pow_scrypt_log_n = 0".to_owned(),
            "torii.faucet.pow_scrypt_log_n",
        ),
    ] {
        let text = refusal(from, &to);
        let (start, names) = text.split_once(": it names ").expect(&text);
        assert_eq!(start, "the node of this release refuses the finished file");
        let names = names.strip_suffix("; its --check-config says why").unwrap();
        assert!(names.split(", ").any(|found| found == name), "{text}");
    }
}

/// The live files hold the key of the node itself, and the template names a file for it.
#[test]
fn a_file_that_holds_the_key_of_the_node_is_checked_with_that_key() {
    let own = pair(35, Algorithm::BlsNormal);
    let text = finished();
    let table = parse(&text).unwrap();
    let key = table["public_key"].as_str().unwrap();
    let proof = table["trusted_peers_pop"][0]["pop_hex"].as_str().unwrap();
    let new_proof = hex::encode(consensus_pop_prove(own.private_key()).unwrap());
    let text = text
        .replace(key, &own.public_key().to_string())
        .replace(proof, &new_proof);
    let check = |inside: &KeyPair| {
        let text = replace_once(
            &text,
            "private_key_file = \"/run/secrets/iroha/taira-validator-private-key\"\n",
            &format!("private_key = \"{}\"\n", private(inside)),
        );
        check_finished(Path::new("live.toml"), &parse(&text).unwrap())
    };
    check(&own).unwrap();
    let other = pair(36, Algorithm::BlsNormal);
    let refused = without_values(check(&other).unwrap_err().to_string());
    assert!(
        refused.starts_with("the node of this release refuses the finished file: "),
        "{refused}"
    );
    assert!(!refused.contains(&private(&other)), "{refused}");
}

#[test]
fn a_key_file_is_fine_without_its_public_key_and_beside_a_faucet_that_is_off() {
    let text = finished();
    let table = parse(&text).unwrap();
    let transport = table["soranet_transport_public_key"].as_str().unwrap();
    let line = format!("soranet_transport_public_key = \"{transport}\"\n");
    for changed in [
        replace_once(&text, &line, ""),
        replace_once(
            &replace_once(&text, &account(FAUCET)[1], "nobody"),
            "[torii.faucet]\nenabled = true\n",
            "[torii.faucet]\nenabled = false\n",
        ),
    ] {
        check_finished(Path::new("live.toml"), &parse(&changed).unwrap()).unwrap();
    }
}

#[test]
fn only_whole_names_of_the_file_are_found_in_a_text() {
    let names = [
        "gov.bond_escrow_account",
        "network.max_frame_bytes",
        "network.max_frame_bytes_connect",
        "nexus.lane_catalog[].alias",
        "sorafs.storage.native_transaction_signers.*.authority",
        "chain",
        "public_key",
    ];
    let names = names.map(str::to_owned).into();
    let found = |text: &str| named(text, &names).join(" ");
    assert_eq!(
        found("invalid gov.bond_escrow_account: `x`"),
        "gov.bond_escrow_account"
    );
    assert_eq!(
        found("`network.max_frame_bytes_connect`."),
        "network.max_frame_bytes_connect"
    );
    assert_eq!(
        found("nexus.lane_catalog[3].alias, sorafs.storage.native_transaction_signers.x"),
        "nexus.lane_catalog"
    );
    assert_eq!(found("public_key; the chain gov"), "public_key");
    assert_eq!(found("my_public_key xnetwork.max_frame_bytes"), "");
    assert_eq!(
        node_refusal("chain", &names),
        "the node of this release refuses the finished file: it names no setting of the file; its --check-config says why"
    );
}
