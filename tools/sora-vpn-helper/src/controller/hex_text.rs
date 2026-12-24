//! Fixed-size values in lowercase hexadecimal, such as session identifiers.

use crate::controller::error::{ControllerError, invalid};

/// Parse the only accepted form, 32 lowercase hexadecimal characters.
pub(crate) fn parse_session_id(text: &str) -> Result<[u8; 16], ControllerError> {
    parse_hex(text, "sessionId")
}

/// Parse exactly `N` bytes in lowercase hexadecimal.
pub(crate) fn parse_hex<const N: usize>(
    text: &str,
    label: &str,
) -> Result<[u8; N], ControllerError> {
    let mut bytes = [0_u8; N];
    if text.bytes().any(|byte| byte.is_ascii_uppercase())
        || hex::decode_to_slice(text, &mut bytes).is_err()
    {
        return invalid(format!(
            "{label} must be exactly {} lowercase hexadecimal characters",
            2 * N
        ));
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_session_id_has_one_text_form() {
        let text = "00112233445566778899aabbccddeeff";
        assert_eq!(
            hex::encode(parse_session_id(text).expect("session id")),
            text
        );
        for other in [
            "",
            "00112233445566778899aabbccddeef",
            "00112233445566778899aabbccddeeff00",
            "00112233445566778899AABBCCDDEEFF",
            "0x112233445566778899aabbccddeeff",
            " 0112233445566778899aabbccddeeff",
            "../../../../etc/passwd0000000000",
        ] {
            assert!(parse_session_id(other).is_err(), "{other}");
        }
    }
}
