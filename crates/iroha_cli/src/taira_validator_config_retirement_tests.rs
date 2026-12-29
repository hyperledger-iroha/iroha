//! Focused semantic and public receipt tests for exact validator config retirement.
use super::*;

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
fn retirement_expands_only_base_kura_and_preserves_explicit_caps() {
    let expanded = BASE_STORAGE
        .replace("4294967296", "5368709120")
        .replace("2500", "4000")
        .replace("1250", "1000")
        .replace("6250", "5000");
    for (keep, retire) in [
        ("", ""),
        (
            "[kura]\nmax_disk_usage_bytes = 536870912\n[zk]\nenable_verifiers = true\n[soracloud_runtime]\n",
            SHIPPED_EGRESS,
        ),
    ] {
        let input = format!("{BASE_STORAGE}{keep}{retire}");
        let (output, changed) = project(input.as_bytes()).unwrap();
        assert!(changed);
        let actual: toml::Table = toml::from_str(std::str::from_utf8(&output).unwrap()).unwrap();
        let expected: toml::Table = toml::from_str(&format!("{expanded}{keep}")).unwrap();
        assert_eq!(actual, expected);
        let (again, changed) = project(&output).unwrap();
        assert!(!changed);
        assert_eq!(again.as_slice(), output.as_slice());
    }
}

#[test]
fn retirement_expands_the_shipped_taira_profile_without_changing_other_fields() {
    let original = include_bytes!("../../../configs/soranexus/taira/config.toml");
    let (output, changed) = project(original).unwrap();
    assert!(changed);
    let mut expected: toml::Table = toml::from_str(std::str::from_utf8(original).unwrap()).unwrap();
    let storage = expected["nexus"]["storage"].as_table_mut().unwrap();
    storage.insert(
        "local_budget_bytes".into(),
        toml::Value::Integer(5_368_709_120),
    );
    storage.insert(
        "disk_budget_weights".into(),
        toml::Value::Table(toml::toml! {
            kura_blocks_bps = 4000
            wsv_snapshots_bps = 1000
            sorafs_bps = 5000
        }),
    );
    let actual: toml::Table = toml::from_str(std::str::from_utf8(&output).unwrap()).unwrap();
    assert_eq!(actual, expected);
    let (again, changed) = project(&output).unwrap();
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
        let (output, changed) = project(input.as_bytes()).unwrap();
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
        let (output, changed) = project(input.as_bytes()).unwrap();
        assert!(changed);
        let actual: toml::Table = toml::from_str(std::str::from_utf8(&output).unwrap()).unwrap();
        assert_eq!(actual, expected);
        let (again, changed) = project(&output).unwrap();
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
        assert!(project(input.as_bytes()).is_err());
    }
}

#[test]
fn retirement_preserves_every_other_toml_value() {
    let original = b"private_key = 'untouched'\n[genesis]\nfile = '/private/genesis.signed'\n[sumeragi]\nrecords_dir = '/state/records'\n[zk]\nenable_verifiers = true\n[zk.halo2]\nk = 16\n[zk.stark]\nlimit = 7\n";
    let (projected, changed) = project(original).unwrap();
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
    let (again, changed) = project(&projected).unwrap();
    assert!(!changed);
    assert_eq!(again.as_slice(), projected.as_slice());
}

#[test]
fn retirement_noop_preserves_exact_original_bytes() {
    for original in [
        b"# comment\n[zk]\nenable_verifiers = true\n".as_slice(),
        b"[sumeragi]\nrecords_dir = 'state'\n",
    ] {
        let (output, changed) = project(original).unwrap();
        assert!(!changed);
        assert_eq!(output.as_slice(), original);
    }
    let (output, changed) = project(b"[zk.halo2]\n").unwrap();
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
        assert!(project(bytes).is_err());
    }
    assert!(
        project(&vec![
            b' ';
            usize::try_from(LIMIT)
                .expect("bounded input limit fits usize")
                + 1
        ])
        .is_err()
    );
}
