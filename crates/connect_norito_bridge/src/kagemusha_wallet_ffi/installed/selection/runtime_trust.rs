//! Immutable application trust shared by runtime admission and mobile packaging.

include!(concat!(
    env!("OUT_DIR"),
    "/kagemusha_wallet_runtime_trust.rs"
));

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(
    dead_code,
    reason = "The immutable native build selects one configured deployment authority; unselected variants remain for other builds."
)]
#[repr(u8)]
pub(super) enum RuntimeAuthority {
    // Tag 1 is retired and must never select another authority.
    BoiTairaV1 = 2,
    CbsiReleaseV1 = 3,
    ApplicationReleaseV1 = 4,
    BoiTairaV2 = 5,
}

/// Mobile packagers read the authority tag and Ed25519 key from the same immutable
/// value that authenticates the application manifest. Tag zero denotes no installed trust.
#[repr(C)]
struct EncodedRuntimeTrust {
    authority: u8,
    public_key: [u8; 32],
}

const _: () = assert!(size_of::<EncodedRuntimeTrust>() == 33);

#[used]
#[cfg_attr(target_os = "android", unsafe(link_section = ".iroha.wallet_trust.v1"))]
#[cfg_attr(target_os = "ios", unsafe(link_section = "__TEXT,__iroha_wtrust"))]
#[cfg_attr(
    any(target_os = "android", target_os = "ios"),
    unsafe(export_name = "iroha_wallet_runtime_trust_v1")
)]
static ENCODED_RUNTIME_TRUST: EncodedRuntimeTrust = match INSTALLED_RUNTIME_TRUST {
    Some((authority, public_key)) => EncodedRuntimeTrust {
        authority: authority as u8,
        public_key,
    },
    None => EncodedRuntimeTrust {
        authority: 0,
        public_key: [0; 32],
    },
};

fn authority_from_tag(tag: u8) -> Option<RuntimeAuthority> {
    match tag {
        2 => Some(RuntimeAuthority::BoiTairaV1),
        3 => Some(RuntimeAuthority::CbsiReleaseV1),
        4 => Some(RuntimeAuthority::ApplicationReleaseV1),
        5 => Some(RuntimeAuthority::BoiTairaV2),
        _ => None,
    }
}

pub(super) fn installed() -> Option<(RuntimeAuthority, &'static [u8; 32])> {
    Some((
        authority_from_tag(ENCODED_RUNTIME_TRUST.authority)?,
        &ENCODED_RUNTIME_TRUST.public_key,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installed_authority_tags_preserve_the_mobile_abi_and_reject_retired_tags() {
        for tag in 0..=u8::MAX {
            let expected = match tag {
                2 => Some(RuntimeAuthority::BoiTairaV1),
                3 => Some(RuntimeAuthority::CbsiReleaseV1),
                4 => Some(RuntimeAuthority::ApplicationReleaseV1),
                5 => Some(RuntimeAuthority::BoiTairaV2),
                _ => None,
            };
            assert_eq!(authority_from_tag(tag), expected);
            if let Some(authority) = expected {
                assert_eq!(authority as u8, tag);
            }
        }
        assert_eq!(
            installed(),
            INSTALLED_RUNTIME_TRUST
                .as_ref()
                .map(|(authority, key)| (*authority, key))
        );
    }
}
