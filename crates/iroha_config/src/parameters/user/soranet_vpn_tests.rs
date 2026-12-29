use super::*;

#[test]
fn soranet_vpn_allows_zero_cover_ratio() {
    let cfg = SoranetVpn {
        cover_to_data_per_mille: 0,
        ..SoranetVpn::default()
    };
    let parsed = cfg.parse();
    assert_eq!(0, parsed.cover_to_data_per_mille);
}

#[test]
fn soranet_vpn_accepts_maximum_lease_secs() {
    let cfg = SoranetVpn {
        lease_secs: u64::from(u32::MAX),
        exit_class: "HIGH_SECURITY".to_string(),
        ..SoranetVpn::default()
    };
    let parsed = cfg.parse();
    assert_eq!(u64::from(u32::MAX), parsed.lease.as_secs());
    assert_eq!("high-security", parsed.exit_class);
}

#[test]
fn soranet_vpn_accepts_helper_ticket_secret_hex() {
    let cfg = SoranetVpn {
        helper_ticket_secret_hex: Some("ab".repeat(32)),
        ..SoranetVpn::default()
    };
    let parsed = cfg.parse();
    assert_eq!(Some([0xAB; 32]), parsed.helper_ticket_secret);
}

#[test]
fn soranet_vpn_defaults_to_disabled() {
    let parsed = SoranetVpn::default().parse();
    assert!(!parsed.enabled);
    assert_eq!(parsed.fee_asset_id, defaults::soranet::vpn::fee_asset_id());
    assert_eq!(parsed.route_pushes, defaults::soranet::vpn::route_pushes());
    assert_eq!(parsed.dns_servers, defaults::soranet::vpn::dns_servers());
}

#[test]
fn soranet_vpn_rejects_invalid_profiles() {
    type InvalidCase = (&'static str, &'static str, fn(&mut SoranetVpn));

    let cases: &[InvalidCase] = &[
        (
            "soranet_vpn_rejects_invalid_flow_label_bits",
            "network.soranet_vpn.flow_label_bits must be 24",
            |cfg| cfg.flow_label_bits = 23,
        ),
        (
            "soranet_vpn_rejects_mismatched_cell_size_bytes",
            "network.soranet_vpn.cell_size_bytes must equal",
            |cfg| {
                cfg.cell_size_bytes = defaults::soranet::vpn::CELL_SIZE_BYTES.saturating_add(1);
            },
        ),
        (
            "soranet_vpn_enabled_requires_helper_ticket_secret",
            "helper_ticket_secret_hex must be set when VPN is enabled",
            |cfg| {
                cfg.enabled = true;
                cfg.relay_tls_spki_sha256_hex = Some("ab".repeat(32));
            },
        ),
        (
            "soranet_vpn_enabled_requires_relay_tls_pin",
            "VPN is enabled",
            |cfg| {
                cfg.enabled = true;
                cfg.helper_ticket_secret_hex = Some("ab".repeat(32));
            },
        ),
        (
            "soranet_vpn_enabled_requires_non_operator_escrow",
            "escrow_account_id and operator_account_id must be different",
            |cfg| {
                cfg.enabled = true;
                cfg.helper_ticket_secret_hex = Some("ab".repeat(32));
                cfg.relay_tls_spki_sha256_hex = Some("ab".repeat(32));
            },
        ),
        (
            "soranet_vpn_rejects_non_xor_fee_asset",
            "must be charged in XOR",
            |cfg| cfg.fee_asset_id = "pkr#paynet".to_owned(),
        ),
        (
            "soranet_vpn_rejects_overflowing_lease_secs",
            "lease_secs exceeds u32",
            |cfg| cfg.lease_secs = u64::from(u32::MAX) + 1,
        ),
        (
            "soranet_vpn_rejects_short_helper_ticket_secret_hex",
            "helper_ticket_secret_hex must decode to 32 bytes",
            |cfg| cfg.helper_ticket_secret_hex = Some("ab".repeat(16)),
        ),
        (
            "soranet_vpn_rejects_unknown_exit_class",
            "exit_class must be standard|low-latency|high-security",
            |cfg| cfg.exit_class = "ultra".to_owned(),
        ),
    ];

    for &(legacy_test, expected, mutate) in cases {
        let mut cfg = SoranetVpn::default();
        mutate(&mut cfg);
        let panic =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| cfg.parse())).unwrap_err();
        let message = panic
            .downcast_ref::<String>()
            .map(String::as_str)
            .or_else(|| panic.downcast_ref::<&str>().copied())
            .unwrap_or("<non-string panic>");
        assert!(
            message.contains(expected),
            "legacy case {legacy_test} panicked with {message:?}; expected {expected:?}"
        );
    }
}
