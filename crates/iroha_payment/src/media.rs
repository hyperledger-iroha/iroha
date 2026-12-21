//! Shared response media checks and freshness policy for Torii HTTP consumers.

use base64::Engine as _;
use eyre::{Result, WrapErr as _, eyre};
use http::{Response, StatusCode};
use sorafs_manifest::alias_cache::{
    AliasCachePolicy, decode_alias_proof_untrusted_signers, unix_now_secs,
};

/// JSON media type accepted by Torii.
pub const APPLICATION_JSON: &str = "application/json";
/// Binary Norito media type accepted by Torii.
pub const APPLICATION_NORITO: &str = "application/x-norito";
/// Request binary Norito preferentially while permitting a JSON response.
pub const ACCEPT_NORITO_PREFERRED: &str = "application/x-norito, application/json;q=0.8";

/// Whether the value selects one JSON representation with valid media parameters.
#[must_use]
pub fn is_exact_json_content_type(content_type: &str) -> bool {
    is_exact_json_content_type_bytes(content_type.as_bytes())
}

/// Check one JSON media type directly on a raw HTTP header value.
/// A list of alternatives is ambiguous even when each item specifies JSON.
#[must_use]
pub fn is_exact_json_content_type_bytes(bytes: &[u8]) -> bool {
    fn skip_ows(bytes: &[u8], index: &mut usize) {
        while bytes
            .get(*index)
            .is_some_and(|byte| matches!(byte, b' ' | b'\t'))
        {
            *index += 1;
        }
    }
    fn is_token(byte: u8) -> bool {
        byte.is_ascii_alphanumeric()
            || matches!(
                byte,
                b'!' | b'#'
                    | b'$'
                    | b'%'
                    | b'&'
                    | b'\''
                    | b'*'
                    | b'+'
                    | b'-'
                    | b'.'
                    | b'^'
                    | b'_'
                    | b'`'
                    | b'|'
                    | b'~'
            )
    }
    fn is_quoted_text(byte: u8) -> bool {
        byte == b'\t' || matches!(byte, 0x20..=0x21 | 0x23..=0x5b | 0x5d..=0x7e | 0x80..=0xff)
    }
    fn is_quoted_pair(byte: u8) -> bool {
        byte == b'\t' || matches!(byte, 0x20..=0x7e | 0x80..=0xff)
    }

    if bytes.contains(&b',') {
        return false;
    }
    let mut index = 0;
    skip_ows(bytes, &mut index);
    let expected = APPLICATION_JSON.as_bytes();
    let Some(media_type) = bytes.get(index..index.saturating_add(expected.len())) else {
        return false;
    };
    if !media_type.eq_ignore_ascii_case(expected) {
        return false;
    }
    index += expected.len();
    skip_ows(bytes, &mut index);
    while index < bytes.len() {
        if bytes[index] != b';' {
            return false;
        }
        index += 1;
        skip_ows(bytes, &mut index);
        let name_start = index;
        while bytes.get(index).is_some_and(|byte| is_token(*byte)) {
            index += 1;
        }
        if index == name_start || bytes.get(index) != Some(&b'=') {
            return false;
        }
        index += 1;
        match bytes.get(index) {
            Some(b'"') => {
                index += 1;
                let mut closed = false;
                while let Some(&byte) = bytes.get(index) {
                    if byte == b'"' {
                        index += 1;
                        closed = true;
                        break;
                    }
                    if byte == b'\\' {
                        index += 1;
                        if !bytes.get(index).is_some_and(|byte| is_quoted_pair(*byte)) {
                            return false;
                        }
                    } else if !is_quoted_text(byte) {
                        return false;
                    }
                    index += 1;
                }
                if !closed {
                    return false;
                }
            }
            Some(&byte) if is_token(byte) => {
                while bytes.get(index).is_some_and(|byte| is_token(*byte)) {
                    index += 1;
                }
            }
            _ => return false,
        }
        skip_ows(bytes, &mut index);
    }
    true
}

/// Whether the base media type selects the Norito binary codec.
#[must_use]
pub fn is_norito_content_type(content_type: &str) -> bool {
    content_type
        .split(';')
        .next()
        .map(str::trim)
        .is_some_and(|media_type| media_type.eq_ignore_ascii_case(APPLICATION_NORITO))
}

/// Read a single field value without merging duplicate values.
///
/// # Errors
/// Fails if the header is absent or duplicated.
pub fn exact_single_response_header_value<'a>(
    response: &'a Response<Vec<u8>>,
    name: &'static str,
) -> Result<&'a ::http::HeaderValue> {
    let mut values = response.headers().get_all(name).iter();
    let value = values
        .next()
        .ok_or_else(|| eyre!("response omitted `{name}`"))?;
    if values.next().is_some() {
        return Err(eyre!("response duplicated `{name}`"));
    }
    Ok(value)
}

/// Read a single ASCII header without merging duplicate values.
///
/// # Errors
/// Fails if the header is absent, duplicated or contains non-ASCII bytes.
pub fn exact_single_response_header<'a>(
    response: &'a Response<Vec<u8>>,
    name: &'static str,
) -> Result<&'a str> {
    exact_single_response_header_value(response, name)?
        .to_str()
        .wrap_err_with(|| format!("response `{name}` is not canonical ASCII"))
}

/// Read a single raw header without merging duplicate values.
///
/// # Errors
/// Fails if the header is absent or duplicated.
pub fn exact_single_response_header_bytes<'a>(
    response: &'a Response<Vec<u8>>,
    name: &'static str,
) -> Result<&'a [u8]> {
    Ok(exact_single_response_header_value(response, name)?.as_bytes())
}

/// Evaluate any supplied alias proof against the caller's existing freshness policy.
///
/// This only applies to successful alias reads. A fresh proof alone does not
/// authenticate a payment, a committee or a ledger outcome.
///
/// # Errors
/// Rejects ambiguous, malformed or stale alias proof headers.
pub fn enforce_alias_policy(response: &Response<Vec<u8>>, policy: &AliasCachePolicy) -> Result<()> {
    if response.status() != StatusCode::OK {
        return Ok(());
    }
    let headers = response.headers();
    let mut proofs = headers.get_all("sora-proof").iter();
    let Some(proof) = proofs.next() else {
        return Ok(());
    };
    if proofs.next().is_some() {
        return Err(eyre!("response duplicated the Sora-Proof header"));
    }
    let proof = proof
        .to_str()
        .wrap_err("Sora-Proof header must contain valid ASCII")?;
    let proof_bytes = base64::engine::general_purpose::STANDARD
        .decode(proof)
        .wrap_err("failed to decode Sora-Proof header as base64")?;
    let bundle = decode_alias_proof_untrusted_signers(&proof_bytes)
        .wrap_err("invalid alias proof bundle in Sora-Proof header")?;
    let evaluation = policy.evaluate(&bundle, unix_now_secs());
    if evaluation.state.is_servable() {
        return Ok(());
    }
    let alias = headers
        .get("sora-name")
        .and_then(|value| value.to_str().ok())
        .unwrap_or("<unknown>");
    let status_hint = headers
        .get("sora-proof-status")
        .and_then(|value| value.to_str().ok())
        .map(|status| format!("; header reported {status}"))
        .unwrap_or_default();
    Err(eyre!(
        "alias proof for `{alias}` rejected: state {}{status_hint} (age {} seconds)",
        evaluation.status_label(),
        evaluation.age.as_secs()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn media_checks_require_one_json_type_and_preserve_norito_parameters() {
        assert!(is_exact_json_content_type(
            " Application/JSON; charset=\"utf-8\"\t"
        ));
        assert!(is_exact_json_content_type_bytes(
            b"application/json; id=\"a\\\"b\""
        ));
        for invalid in [
            "text/json",
            "application/json; charset=",
            "application/jsonx",
            "application/json, application/json",
            "application/json; p=\"unterminated",
        ] {
            assert!(!is_exact_json_content_type(invalid));
        }
        assert!(is_norito_content_type("Application/X-Norito; version=1"));
        assert!(!is_norito_content_type("application/x-norito+json"));
    }

    #[test]
    fn singleton_headers_distinguish_raw_bytes_from_ascii_and_reject_duplicates() {
        let mut response = Response::new(Vec::new());
        assert!(exact_single_response_header_value(&response, "x-proof").is_err());
        let raw = http::HeaderValue::from_bytes(b"\xff").unwrap();
        response.headers_mut().insert("x-proof", raw.clone());
        assert_eq!(
            exact_single_response_header_bytes(&response, "x-proof").unwrap(),
            b"\xff"
        );
        assert!(exact_single_response_header(&response, "x-proof").is_err());
        response.headers_mut().append("x-proof", raw);
        assert!(exact_single_response_header_bytes(&response, "x-proof").is_err());
    }

    #[test]
    fn supplied_alias_proofs_are_checked_before_accepting_a_success() {
        let ttl = Duration::from_secs(60);
        let policy = AliasCachePolicy::new(ttl, ttl, ttl, ttl, ttl, ttl, ttl, ttl);
        let mut response = Response::new(Vec::new());
        enforce_alias_policy(&response, &policy).unwrap();
        response
            .headers_mut()
            .insert("sora-proof", "!".parse().unwrap());
        assert!(enforce_alias_policy(&response, &policy).is_err());
        response
            .headers_mut()
            .append("sora-proof", "YQ==".parse().unwrap());
        assert!(
            enforce_alias_policy(&response, &policy)
                .unwrap_err()
                .to_string()
                .contains("duplicated")
        );
        *response.status_mut() = StatusCode::NOT_FOUND;
        enforce_alias_policy(&response, &policy).unwrap();
    }
}
