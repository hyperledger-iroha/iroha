//! Registry rules: every domain is distinct, printable, versioned and owned.

use super::*;
use std::collections::BTreeSet;

fn every_domain() -> impl Iterator<Item = ProtocolDomain> {
    ALL.iter().chain(test_only::ALL).copied()
}

/// Whether `domain` carries a version segment: `v` and a decimal number
/// without a leading zero, introduced by `:` or `-` and followed by `:`, `-`
/// or the end.
fn has_version_segment(domain: &[u8]) -> bool {
    domain
        .split(|byte| matches!(*byte, b':' | b'-'))
        .skip(1)
        .any(|segment| match segment {
            [b'v', first, rest @ ..] => {
                matches!(*first, b'1'..=b'9') && rest.iter().all(u8::is_ascii_digit)
            }
            _ => false,
        })
}

#[test]
fn domains_are_pairwise_distinct() {
    let mut seen = BTreeSet::new();
    for domain in every_domain() {
        assert!(
            seen.insert(domain.as_bytes()),
            "duplicate protocol domain {:?}",
            String::from_utf8_lossy(domain.as_bytes())
        );
    }
    assert_eq!(seen.len(), ALL.len() + test_only::ALL.len());
}

#[test]
fn domains_are_printable_ascii_with_a_version_and_an_owner() {
    for domain in every_domain() {
        let text = String::from_utf8_lossy(domain.as_bytes());
        assert!(!domain.as_bytes().is_empty());
        assert!(
            domain.as_bytes().iter().all(u8::is_ascii_graphic),
            "{text} must be printable ASCII without spaces"
        );
        assert!(
            has_version_segment(domain.as_bytes()),
            "{text} has no version segment"
        );
        assert!(!domain.owner().is_empty(), "{text} names no owner");
    }
}

#[test]
fn version_segment_rule() {
    for accepted in [
        &b"iroha:bond:vault:v1"[..],
        b"iroha-native-amx-custody-v1",
        b"iroha:sccp:v1:route-escrow",
        b"a:v12",
    ] {
        assert!(has_version_segment(accepted));
    }
    for refused in [
        &b"iroha:bond:vault"[..],
        b"v1",
        b"iroha:bond:vault:v",
        b"iroha:bond:vault:v01",
        b"iroha:bond:vault:v1a",
        b"iroha:bond:vaultv1",
    ] {
        assert!(!has_version_segment(refused));
    }
}

#[test]
fn domains_moved_from_their_owners_keep_their_bytes() {
    assert_eq!(BOND_VAULT.as_bytes(), b"iroha:bond:vault:v1");
    assert_eq!(SCCP_ROUTE_ESCROW.as_bytes(), b"iroha:sccp:v1:route-escrow");
    assert_eq!(
        FX_CORRIDOR_ESCROW.as_bytes(),
        b"iroha:fx-corridor:escrow-account:v1"
    );
}
