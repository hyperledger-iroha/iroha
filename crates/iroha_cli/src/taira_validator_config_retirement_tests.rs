//! Focused semantic and public receipt tests for exact validator config retirement.
use super::*;

const SHIPPED_EGRESS: &str = r"
[soracloud_runtime.egress]
allowed_hosts = []
default_allow = false
max_bytes_per_minute = 104857600
rate_per_minute = 600
";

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
