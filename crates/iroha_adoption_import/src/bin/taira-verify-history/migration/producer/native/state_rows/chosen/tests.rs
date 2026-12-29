use super::{super::paths, *};
use paths::Rule;

/// A place is passed over only in a kind that goes on by a rule, and the list has one entry for
/// each kind.
#[test]
fn every_entry_is_one_kind_that_goes_on() {
    for (at, chosen) in CHOSEN.iter().enumerate() {
        let (_, rule) = paths::KINDS
            .iter()
            .find(|(kind, _)| chosen.kind.starts_with(kind))
            .unwrap_or_else(|| panic!("{} is no kind of a row", chosen.kind));
        assert!(
            matches!(rule, Rule::Convert | Rule::Carry),
            "{}: {rule:?}",
            chosen.kind
        );
        for other in &CHOSEN[at + 1..] {
            assert!(!other.kind.starts_with(chosen.kind), "{}", other.kind);
            assert!(!chosen.kind.starts_with(other.kind), "{}", other.kind);
        }
    }
}

/// Nothing is passed over in a row that does not have the members of its kind, and nothing in a
/// row of another kind.
#[test]
fn a_row_of_another_form_is_searched_as_a_whole() {
    const CLAIM: &str = "faucet_claim_consumed_v1/aa";
    let claim: StatePath = CLAIM.parse().unwrap();
    // Two members, one that is longer than the row, and a frame without a payload.
    for raw in [&[1, 7, 1, 8][..], &[1, 7, 1, 8, 9, 5], b"NRT0", &[]] {
        let (path, value) = rest(&claim, Some(raw));
        assert_eq!(path, CLAIM);
        assert_eq!(value.as_deref(), Some(raw));
    }
    let three = [1, 7, 1, 8, 2, 5, 6];
    let (_, value) = rest(&claim, Some(&three));
    assert_eq!(value.as_deref(), Some(&[1, 7, 1, 8, 2, 0, 0][..]));
    assert_eq!(rest(&claim, None).1, None);
    let other: StatePath = "lc/aa".parse().unwrap();
    let (path, value) = rest(&other, Some(&three));
    assert_eq!(path, "lc/aa");
    assert_eq!(value.as_deref(), Some(&three[..]));
}

/// The UID in a path, and the digest of a manifest behind its epoch.
#[test]
fn a_chosen_step_of_a_path_is_empty() {
    for (at, expected) in [
        ("asset_uid_policy_v1/aa/bb", "asset_uid_policy_v1/aa/"),
        ("asset_uid_usage_v1/aa/bb/0", "asset_uid_usage_v1/aa//0"),
        ("asset_uid_binding_v1/aa/bb", "asset_uid_binding_v1/aa/bb"),
        (
            "asset_fi_link_attestation_v1/aa/bb/cc/dd",
            "asset_fi_link_attestation_v1/aa/bb/cc/",
        ),
        (
            "sorafs_pin_accounting_v1/expiry/00/aa",
            "sorafs_pin_accounting_v1/expiry/00/",
        ),
        (
            "sorafs_reserve_movement_v1_aa",
            "sorafs_reserve_movement_v1_",
        ),
    ] {
        let path: StatePath = at.parse().unwrap();
        assert_eq!(rest(&path, None).0, expected);
    }
}
