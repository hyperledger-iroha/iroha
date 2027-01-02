//! Focused semantic and public receipt tests for exact validator config retirement.
use super::*;

#[test]
fn retirement_requires_the_updater_that_budgets_four_gib_per_seat() {
    assert!(current_request_schema(
        "taira.validator-config-retirement.request.v2"
    ));
    assert!(!current_request_schema(
        "taira.validator-config-retirement.request.v1"
    ));
    assert!(!current_request_schema(
        "taira.validator-config-retirement.request.v2 "
    ));
}

const SHIPPED_EGRESS: &str = r"
[soracloud_runtime.egress]
allowed_hosts = []
default_allow = false
max_bytes_per_minute = 104857600
rate_per_minute = 600
";

const BASE_STORAGE: &str = r"
chain = 'fc56984b-2be7-431d-840e-21514d1883f0'
chain_discriminant = 369
[sorafs.storage]
enabled = false
max_capacity_bytes = 2684354560
[nexus.storage]
local_budget_bytes = 4294967296
max_wsv_memory_bytes = 268435456
[nexus.storage.disk_budget_weights]
kura_blocks_bps = 2500
wsv_snapshots_bps = 1250
sorafs_bps = 6250
";

#[test]
fn retirement_expands_only_retained_kura_and_preserves_explicit_caps() {
    let previous = BASE_STORAGE
        .replace("4294967296", "5368709120")
        .replace("2500", "4000")
        .replace("1250", "1000")
        .replace("6250", "5000");
    let retained = BASE_STORAGE
        .replace("4294967296", "8589934592")
        .replace("sorafs_bps = 6250", "sorafs_bps = 3125")
        .replace("kura_blocks_bps = 2500", "kura_blocks_bps = 6250")
        .replace("wsv_snapshots_bps = 1250", "wsv_snapshots_bps = 625");
    for drift in [
        previous.replace("4000", "4001").replace("1000", "999"),
        previous.replace("5368709120", "4294967296"),
        BASE_STORAGE.replace("4294967296", "5368709120"),
        previous.replace("enabled = false", "enabled = true"),
        previous.replace("2684354560", "2684354561"),
        previous.replace(
            "max_wsv_memory_bytes = 268435456",
            "max_wsv_memory_bytes = 268435457",
        ),
        format!("{previous}extra = 0\n"),
    ] {
        let (out, changed) = project(drift.as_bytes(), None).unwrap();
        assert!(!changed);
        assert_eq!(out.as_slice(), drift.as_bytes());
    }
    for source in [BASE_STORAGE, &previous] {
        for (keep, retire) in [
            ("", ""),
            (
                "[kura]\nmax_disk_usage_bytes = 536870912\n[zk]\nenable_verifiers = true\n[soracloud_runtime]\n",
                SHIPPED_EGRESS,
            ),
        ] {
            let input = format!("{source}{keep}{retire}");
            let (output, changed) = project(input.as_bytes(), None).unwrap();
            assert!(changed);
            let actual: toml::Table =
                toml::from_str(std::str::from_utf8(&output).unwrap()).unwrap();
            let expected: toml::Table = toml::from_str(&format!("{retained}{keep}")).unwrap();
            assert_eq!(actual, expected);
            let (again, changed) = project(&output, None).unwrap();
            assert!(!changed);
            assert_eq!(again.as_slice(), output.as_slice());
        }
    }
}

#[test]
fn retirement_expands_the_first_taira_profile_without_changing_other_fields() {
    let shipped = include_str!("../../../configs/soranexus/taira/config.toml");
    // A new network starts with its final storage profile. Nothing migrates it.
    let (output, changed) = project(shipped.as_bytes(), None).unwrap();
    assert!(!changed);
    assert_eq!(output.as_slice(), shipped.as_bytes());

    let first: toml::Table = toml::from_str(BASE_STORAGE).unwrap();
    let mut original: toml::Table = toml::from_str(shipped).unwrap();
    original["nexus"]
        .as_table_mut()
        .unwrap()
        .insert("storage".into(), first["nexus"]["storage"].clone());
    let (output, changed) = project(toml::to_string(&original).unwrap().as_bytes(), None).unwrap();
    assert!(changed);
    let mut expected = original;
    let storage = expected["nexus"]["storage"].as_table_mut().unwrap();
    storage.insert(
        "local_budget_bytes".into(),
        toml::Value::Integer(8_589_934_592),
    );
    storage.insert(
        "disk_budget_weights".into(),
        toml::Value::Table(toml::toml! {
            kura_blocks_bps = 6250
            wsv_snapshots_bps = 625
            sorafs_bps = 3125
        }),
    );
    let actual: toml::Table = toml::from_str(std::str::from_utf8(&output).unwrap()).unwrap();
    assert_eq!(actual, expected);
    let (again, changed) = project(&output, None).unwrap();
    assert!(!changed);
    assert_eq!(again.as_slice(), output.as_slice());
}

#[test]
fn retirement_leaves_other_networks_providers_and_custom_storage_untouched() {
    let provider = BASE_STORAGE
        .replace("enabled = false", "enabled = true")
        .replace("2684354560", "8053063680")
        .replace("4294967296", "12884901888");
    for input in [
        provider,
        BASE_STORAGE.replace("fc56984b", "ac56984b"),
        BASE_STORAGE.replace("369", "370"),
        BASE_STORAGE.replace("369", "'369'"),
        BASE_STORAGE.replace("enabled = false", ""),
        BASE_STORAGE.replace("false", "true"),
        BASE_STORAGE.replace("2684354560", "2684354559"),
        BASE_STORAGE.replace("4294967296", "4294967295"),
        BASE_STORAGE.replace(
            "max_wsv_memory_bytes = 268435456",
            "max_wsv_memory_bytes = 1",
        ),
        BASE_STORAGE.replace("2500", "2501").replace("1250", "1249"),
        BASE_STORAGE.replace("1250", "1251"),
        BASE_STORAGE.replace("6250", "6249"),
        BASE_STORAGE.replace("kura_blocks_bps = 2500", ""),
        BASE_STORAGE.replace("2500", "'2500'"),
        format!("{BASE_STORAGE}additional_bps = 0\n"),
        BASE_STORAGE.replace(
            "[nexus.storage.disk_budget_weights]",
            "disk_budget_weights = 1",
        ),
    ] {
        let (output, changed) = project(input.as_bytes(), None).unwrap();
        assert!(!changed);
        assert_eq!(output.as_slice(), input.as_bytes());
    }
}

#[test]
fn retirement_removes_shipped_egress_with_or_without_halo2() {
    let keep = "[soracloud_runtime]\nproduction_mode = true\n[soracloud_runtime.inrou]\nenabled = true\n[zk]\nenable_verifiers = true\n";
    let expected: toml::Table = toml::from_str(keep).unwrap();
    for extra in ["", "[zk.halo2]\nk = 16\n"] {
        let input = format!("{keep}{extra}{SHIPPED_EGRESS}");
        let (output, changed) = project(input.as_bytes(), None).unwrap();
        assert!(changed);
        let actual: toml::Table = toml::from_str(std::str::from_utf8(&output).unwrap()).unwrap();
        assert_eq!(actual, expected);
        let (again, changed) = project(&output, None).unwrap();
        assert!(!changed);
        assert_eq!(again.as_slice(), output.as_slice());
    }
}

#[test]
fn retirement_refuses_changed_or_ambiguous_egress_policy() {
    for input in [
        SHIPPED_EGRESS.replace("false", "true"),
        SHIPPED_EGRESS.replace("[]", "['example.org']"),
        SHIPPED_EGRESS.replace("104857600", "1048576"),
        SHIPPED_EGRESS.replace("= 600", "= 60"),
        SHIPPED_EGRESS.replace("rate_per_minute = 600", ""),
        format!("{SHIPPED_EGRESS}extra = false\n"),
        "[soracloud_runtime]\negress = false".into(),
        "soracloud_runtime = 0".into(),
    ] {
        assert!(project(input.as_bytes(), None).is_err());
    }
}

#[test]
fn retirement_preserves_every_other_toml_value() {
    let original = b"private_key = 'untouched'\n[genesis]\nfile = '/private/genesis.signed'\n[sumeragi]\nrecords_dir = '/state/records'\n[zk]\nenable_verifiers = true\n[zk.halo2]\nk = 16\n[zk.stark]\nlimit = 7\n";
    let (projected, changed) = project(original, None).unwrap();
    assert!(changed);
    let mut expected: toml::Table = toml::from_str(std::str::from_utf8(original).unwrap()).unwrap();
    expected
        .get_mut("zk")
        .unwrap()
        .as_table_mut()
        .unwrap()
        .remove("halo2");
    let actual: toml::Table = toml::from_str(std::str::from_utf8(&projected).unwrap()).unwrap();
    assert_eq!(actual, expected);
    let (again, changed) = project(&projected, None).unwrap();
    assert!(!changed);
    assert_eq!(again.as_slice(), projected.as_slice());
}

#[test]
fn retirement_noop_preserves_exact_original_bytes() {
    for original in [
        b"# comment\n[zk]\nenable_verifiers = true\n".as_slice(),
        b"[sumeragi]\nrecords_dir = 'state'\n",
    ] {
        let (output, changed) = project(original, None).unwrap();
        assert!(!changed);
        assert_eq!(output.as_slice(), original);
    }
    let (output, changed) = project(b"[zk.halo2]\n", None).unwrap();
    assert!(changed);
    let table: toml::Table = toml::from_str(std::str::from_utf8(&output).unwrap()).unwrap();
    assert!(table["zk"].as_table().unwrap().is_empty());
}

#[test]
fn retirement_rejects_inherited_malformed_or_non_table_inputs() {
    for bytes in [
        b"extends = 'elsewhere'\n[zk.halo2]\n".as_slice(),
        b"profile = 'other'\n",
        b"zk = 9",
        b"[zk]\nhalo2 = 'not table'",
        b"bad = [",
        b"",
        &[255u8],
    ] {
        assert!(project(bytes, None).is_err());
    }
    assert!(
        project(
            &vec![b' '; usize::try_from(LIMIT).expect("bounded input limit fits usize") + 1],
            None,
        )
        .is_err()
    );
}

#[test]
fn retirement_checks_each_projected_runtime_before_staging() {
    let mut table: toml::Table = include_str!("../../iroha_config/tests/fixtures/base.toml")
        .parse()
        .unwrap();
    table.extend(BASE_STORAGE.parse::<toml::Table>().unwrap());
    let source = toml::to_string(&table).unwrap();
    let path = Path::new("/retirement-test/validator.toml");
    assert!(validate_config(source.as_bytes(), path).is_err());
    let (candidate, changed) = project(source.as_bytes(), None).unwrap();
    assert!(changed);
    validate_config(&candidate, path).unwrap();
    let canonical = source
        .replace("4294967296", "21474836480")
        .replace("kura_blocks_bps = 2500", "kura_blocks_bps = 8500")
        .replace("wsv_snapshots_bps = 1250", "wsv_snapshots_bps = 250")
        .replace("sorafs_bps = 6250", "sorafs_bps = 1250");
    let (unchanged, changed) = project(canonical.as_bytes(), None).unwrap();
    assert!(!changed);
    validate_config(&unchanged, path).unwrap();
    let staged = std::str::from_utf8(&candidate).unwrap();
    for drift in [
        staged.replace("8589934592", "5368709120"),
        staged
            .replace("kura_blocks_bps = 6250", "kura_blocks_bps = 6251")
            .replace("sorafs_bps = 3125", "sorafs_bps = 3124"),
        format!("{staged}\n[kura]\ninit_mode = 'fast'\n"),
        format!("{staged}\n[kura]\nmax_disk_usage_bytes = 2147483648\n"),
        format!("{staged}\n[kura.fastpq_artifacts]\nmax_artifacts = 16384\n"),
    ] {
        assert!(validate_config(drift.as_bytes(), path).is_err());
    }
}

const VALIDATOR: &[u8] = b"private_key = 'untouched'\n[torii]\naddress = '127.0.0.1:1'\n[torii.faucet]\namount = 7\n[zk]\nenable_verifiers = true\n";
const PROGRAMS: &[u8] =
    b"[[programs]]\nprogram_id = 'one'\nsecret_hex = 'aa'\n[[programs]]\nprogram_id = 'two'\n";

fn table(bytes: &[u8]) -> toml::Table {
    toml::from_str(std::str::from_utf8(bytes).unwrap()).unwrap()
}

#[test]
fn ram_lfe_selection_adds_replaces_and_removes_only_its_table() {
    let (added, changed) = project(VALIDATOR, Some(PROGRAMS)).unwrap();
    assert!(changed);
    let mut expected = table(VALIDATOR);
    expected["torii"]
        .as_table_mut()
        .unwrap()
        .insert("ram_lfe".into(), toml::Value::Table(table(PROGRAMS)));
    assert_eq!(table(&added), expected);

    // The same provisioned file leaves an updated config byte-exact.
    let (again, changed) = project(&added, Some(PROGRAMS)).unwrap();
    assert!(!changed);
    assert_eq!(again.as_slice(), added.as_slice());
    // Without a provisioned file an existing selection is retained.
    let (kept, changed) = project(&added, None).unwrap();
    assert!(!changed);
    assert_eq!(kept.as_slice(), added.as_slice());

    let next = b"[[programs]]\nprogram_id = 'three'\n";
    let (replaced, changed) = project(&added, Some(next)).unwrap();
    assert!(changed);
    assert_eq!(
        table(&replaced)["torii"]["ram_lfe"].as_table().unwrap(),
        &table(next)
    );

    let (removed, changed) = project(&added, Some(b"programs = []\n")).unwrap();
    assert!(changed);
    assert_eq!(table(&removed), table(VALIDATOR));
    let (vacant, changed) = project(VALIDATOR, Some(b"programs = []\n")).unwrap();
    assert!(!changed);
    assert_eq!(vacant.as_slice(), VALIDATOR);
}

#[test]
fn ram_lfe_selection_combines_with_the_retired_table() {
    let mut keep = VALIDATOR.to_vec();
    keep.extend_from_slice(b"[soracloud_runtime]\nproduction_mode = true\n");
    let mut original = keep.clone();
    original.extend_from_slice(SHIPPED_EGRESS.as_bytes());
    original.extend_from_slice(b"[zk.halo2]\nk = 16\n");
    let (projected, changed) = project(&original, Some(PROGRAMS)).unwrap();
    assert!(changed);
    let (expected, _) = project(&keep, Some(PROGRAMS)).unwrap();
    assert_eq!(table(&projected), table(&expected));
}

#[test]
fn ram_lfe_selection_rejects_other_shapes() {
    for input in [
        b"".as_slice(),
        b"bad = [",
        &[255u8],
        b"programs = 'one'\n",
        b"programs = ['one']\n",
        b"[programs]\nprogram_id = 'one'\n",
        b"address = '0.0.0.0:1'\n[[programs]]\nprogram_id = 'one'\n",
        b"[torii.ram_lfe]\nprograms = []\n",
    ] {
        assert!(project(VALIDATOR, Some(input)).is_err());
    }
    assert!(project(b"[zk]\nenable_verifiers = true\n", Some(PROGRAMS)).is_err());
    let oversized = vec![b' '; usize::try_from(LIMIT).expect("bounded input limit fits usize") + 1];
    assert!(project(VALIDATOR, Some(&oversized)).is_err());
}

#[test]
fn retained_ram_lfe_input_is_an_operation_sibling() {
    let parent = Path::new("/data/taira-kusd/srv/taira/taira-validator-1/releases/c/config");
    assert_eq!(
        retained_ram_lfe(&parent.join(".config.toml.update-1.retirement-original")).unwrap(),
        parent.join(".config.toml.update-1.retirement-ram-lfe")
    );
    assert!(retained_ram_lfe(&parent.join("config.toml")).is_err());
}

#[test]
fn ram_lfe_selection_combines_with_the_storage_expansion() {
    let mut input = BASE_STORAGE.to_owned();
    input.push_str("[torii]\naddress = '127.0.0.1:1'\n");
    let (expanded, changed) = project(input.as_bytes(), None).unwrap();
    assert!(changed);
    let (both, changed) = project(input.as_bytes(), Some(PROGRAMS)).unwrap();
    assert!(changed);
    let mut expected = table(&expanded);
    expected["torii"]
        .as_table_mut()
        .unwrap()
        .insert("ram_lfe".into(), toml::Value::Table(table(PROGRAMS)));
    assert_eq!(table(&both), expected);
    let (again, changed) = project(&both, Some(PROGRAMS)).unwrap();
    assert!(!changed);
    assert_eq!(again.as_slice(), both.as_slice());
}
