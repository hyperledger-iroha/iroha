//! Module with multihash implementation
use crate::{Algorithm, ParseError, varint};
use std::{
    format,
    string::{String, ToString as _},
};
use zeroize::Zeroizing;
fn multihash_hex_len(mut digest_function: u64, payload_len: usize) -> Option<usize> {
    let mut header_bytes = 1_usize;
    while digest_function >= 0x80 {
        digest_function >>= 7;
        header_bytes = header_bytes.checked_add(1)?;
    }
    let mut encoded_len = u64::try_from(payload_len).ok()?;
    header_bytes = header_bytes.checked_add(1)?;
    while encoded_len >= 0x80 {
        encoded_len >>= 7;
        header_bytes = header_bytes.checked_add(1)?;
    }
    header_bytes
        .checked_add(payload_len)
        .and_then(|bytes| bytes.checked_mul(2))
}

fn push_lower_varint_hex(mut value: u64, output: &mut String) {
    loop {
        let mut byte = (value & 0x7f) as u8;
        value >>= 7;
        if value != 0 {
            byte |= 0x80;
        }
        push_hex_byte(byte, b"0123456789abcdef", output);
        if value == 0 {
            return;
        }
    }
}

fn push_hex_byte(byte: u8, alphabet: &[u8; 16], output: &mut String) {
    output.push(char::from(alphabet[usize::from(byte >> 4)]));
    output.push(char::from(alphabet[usize::from(byte & 0x0f)]));
}

pub(super) fn encode_public_key_parts<const N: usize>(
    algorithm: Algorithm,
    prefixed: bool,
    parts: [&[u8]; N],
) -> Result<String, ParseError> {
    encode_key_parts(
        algorithm,
        digest_function_public::encode(algorithm),
        prefixed,
        parts,
    )
}

pub(super) fn encode_private_key_parts<const N: usize>(
    algorithm: Algorithm,
    prefixed: bool,
    parts: [&[u8]; N],
) -> Result<String, ParseError> {
    encode_key_parts(
        algorithm,
        digest_function_private::encode(algorithm),
        prefixed,
        parts,
    )
}

fn encode_key_parts<const N: usize>(
    algorithm: Algorithm,
    digest: DigestFunction,
    prefixed: bool,
    parts: [&[u8]; N],
) -> Result<String, ParseError> {
    let prefix = prefixed.then(|| algorithm.as_static_str());
    let payload_len = parts
        .iter()
        .try_fold(0_usize, |len, part| len.checked_add(part.len()));
    let length_overflow = || ParseError::Invalid("key multihash length overflow".into());
    let len = payload_len.ok_or_else(length_overflow)?;
    let capacity = multihash_hex_len(digest, len)
        .and_then(|hex| hex.checked_add(prefix.map_or(0, |p| p.len() + 1)))
        .ok_or_else(length_overflow)?;
    let mut output = String::new();
    output
        .try_reserve_exact(capacity)
        .map_err(|_| ParseError::Invalid("failed to allocate key multihash".into()))?;
    if let Some(prefix) = prefix {
        output.push_str(prefix);
        output.push(':');
    }
    push_lower_varint_hex(digest, &mut output);
    push_lower_varint_hex(len as u64, &mut output);
    let mut bytes = output.into_bytes();
    for part in parts {
        let start = bytes.len();
        bytes.resize(start + 2 * part.len(), 0);
        upper_hex_into(part, &mut bytes[start..]);
    }
    Ok(String::from_utf8(bytes).expect("algorithm name and hexadecimal bytes are ASCII"))
}

// Decimal digits are contiguous in ASCII. The gap from '9' to 'A' costs
// seven extra code points; the independent nibbles can be encoded in parallel.
fn upper_hex_into(input: &[u8], output: &mut [u8]) {
    debug_assert_eq!(output.len(), 2 * input.len());
    let digit = |nibble: u8| b'0' + nibble + 7 * u8::from(nibble > 9);
    for (pair, &byte) in output.as_chunks_mut::<2>().0.iter_mut().zip(input) {
        *pair = [digit(byte >> 4), digit(byte & 15)];
    }
}

pub(super) fn fmt_upper_hex(input: &[u8], f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
    let mut buffer = [0; 128];
    for chunk in input.chunks(buffer.len() / 2) {
        let text = &mut buffer[..2 * chunk.len()];
        upper_hex_into(chunk, text);
        f.write_str(core::str::from_utf8(text).expect("hexadecimal digits are ASCII"))?;
    }
    Ok(())
}

/// Decode a public key from either a bare multihash hex string or an
/// algorithm-prefixed form like "ed25519:<multihash-hex>".
/// Input must be canonical multihash hex (varint bytes lowercase, payload uppercase);
/// `0x` prefixes are rejected.
pub fn with_public_key_str<T>(
    s: &str,
    use_payload: impl FnOnce(Algorithm, &[u8]) -> Result<T, ParseError>,
) -> Result<T, ParseError> {
    with_key_str(
        s,
        digest_function_public::decode,
        |len| vec![0; len],
        use_payload,
    )
}
/// Borrowed, allocation-free canonical public-key multihash components.
pub struct BorrowedPublicKeyHex<'a> {
    pub(super) algorithm: Algorithm,
    pub(super) payload_hex: &'a str,
}
/// Longest canonical public-key literal accepted by the current protocol.
pub const MAX_PUBLIC_KEY_LITERAL_BYTES: usize =
    28 + 1 + 2 * (2 + 2 + crate::MAX_PUBLIC_KEY_PAYLOAD_BYTES);
/// Parse canonical bare public-key multihash text without allocating payload or diagnostics.
pub fn decode_public_key_str_borrowed(encoded: &str) -> Option<BorrowedPublicKeyHex<'_>> {
    if encoded.len() > MAX_PUBLIC_KEY_LITERAL_BYTES {
        return None;
    }
    if encoded.len() < 4 || !encoded.len().is_multiple_of(2) {
        return None;
    }
    let mut cursor = 0;
    let digest_function = decode_canonical_header_varint(encoded, &mut cursor)?;
    let payload_len =
        usize::try_from(decode_canonical_header_varint(encoded, &mut cursor)?).ok()?;
    if payload_len > crate::MAX_PUBLIC_KEY_PAYLOAD_BYTES
        || encoded.len().checked_sub(cursor)? != payload_len.checked_mul(2)?
    {
        return None;
    }
    let algorithm = digest_function_public::decode_option(digest_function)?;
    let payload_hex = encoded.get(cursor..)?;
    if !payload_hex
        .as_bytes()
        .iter()
        .all(|byte| byte.is_ascii_digit() || (b'A'..=b'F').contains(byte))
    {
        return None;
    }
    Some(BorrowedPublicKeyHex {
        algorithm,
        payload_hex,
    })
}
fn decode_canonical_header_varint(encoded: &str, cursor: &mut usize) -> Option<u64> {
    let mut value = 0_u64;
    let mut shift = 0_u32;
    for index in 0..10 {
        let end = cursor.checked_add(2)?;
        let pair = encoded.as_bytes().get(*cursor..end)?;
        let byte = decode_hex_pair(pair, false)?;
        *cursor = end;
        let low = u64::from(byte & 0x7f);
        if shift == 63 && low > 1 {
            return None;
        }
        value |= low.checked_shl(shift)?;
        if byte & 0x80 == 0 {
            if index != 0 && low == 0 {
                return None;
            }
            return Some(value);
        }
        shift = shift.checked_add(7)?;
    }
    None
}
fn decode_hex_pair(pair: &[u8], uppercase: bool) -> Option<u8> {
    if pair.len() != 2 {
        return None;
    }
    let nibble = |byte| match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'A'..=b'F' if uppercase => Some(byte - b'A' + 10),
        b'a'..=b'f' if !uppercase => Some(byte - b'a' + 10),
        _ => None,
    };
    Some((nibble(pair[0])? << 4) | nibble(pair[1])?)
}
/// Decode one canonical uppercase public-key payload byte.
pub fn decode_public_key_payload_byte(pair: &[u8]) -> Option<u8> {
    decode_hex_pair(pair, true)
}
/// Return the public-key multicodec value without constructing a multihash.
pub fn public_key_digest_function(algorithm: Algorithm) -> u64 {
    digest_function_public::encode(algorithm)
}
/// Decode a private key from either a bare multihash hex string or an
/// algorithm-prefixed form like "ml-dsa:<multihash-hex>".
/// Input must be canonical multihash hex (varint bytes lowercase, payload uppercase);
/// `0x` prefixes are rejected.
pub fn with_private_key_str<T>(
    s: &str,
    use_payload: impl FnOnce(Algorithm, &[u8]) -> Result<T, ParseError>,
) -> Result<T, ParseError> {
    with_key_str(
        s,
        digest_function_private::decode,
        |len| Zeroizing::new(vec![0; len]),
        use_payload,
    )
}

fn with_key_str<T, B: AsMut<[u8]>>(
    s: &str,
    identify: fn(DigestFunction) -> Result<Algorithm, ParseError>,
    allocate: impl FnOnce(usize) -> B,
    use_payload: impl FnOnce(Algorithm, &[u8]) -> Result<T, ParseError>,
) -> Result<T, ParseError> {
    let (expected, encoded) = if let Some((prefix, encoded)) = s.split_once(':') {
        let algorithm = prefix.parse::<Algorithm>().map_err(|_| {
            ParseError::Invalid(
                "Unknown key algorithm prefix. Use the algorithm name or omit the prefix".into(),
            )
        })?;
        (Some(algorithm), encoded)
    } else {
        (None, s)
    };
    // Keep the same hexadecimal diagnostics for a marked input. Canonical
    // spelling is checked below after decoding the frame.
    let digits = encoded
        .strip_prefix("0x")
        .or_else(|| encoded.strip_prefix("0X"))
        .unwrap_or(encoded);
    let pairs = checked_hex_pairs(digits.as_bytes()).map_err(|_| {
        // Invalid digits and prefixes may come from a private key. Never
        // interpolate their contents into errors rendered by a config reader.
        let message = match digits.bytes().position(|c| !c.is_ascii_hexdigit()) {
            Some(index) if digits.as_bytes()[index].is_ascii_whitespace() => {
                format!("Key contains whitespace at byte {index}. Remove spaces and line breaks")
            }
            Some(index) => format!("Key contains a non-hexadecimal character at byte {index}"),
            None => "Key has an odd number of hexadecimal digits. Copy the complete key with two digits per byte".into(),
        };
        ParseError::Invalid(message)
    })?;
    let mut storage = allocate(pairs.len());
    let bytes = storage.as_mut();
    decode_hex_pairs(pairs, bytes);
    let (digest_function, payload) = decode_multihash(bytes)?;
    // Hex decoding already checked every digit, and the varints are minimal.
    // Only an optional 0x marker and the letter case can differ from the writer.
    let header_digits = 2 * (bytes.len() - payload.len());
    let (header, body) = encoded.as_bytes().split_at(header_digits);
    if encoded.len() / 2 != bytes.len()
        || header.iter().any(u8::is_ascii_uppercase)
        || body
            .iter()
            .fold(false, |lower, digit| lower | digit.is_ascii_lowercase())
    {
        return Err(ParseError::Invalid(
            "Use lowercase hex for the multihash header and uppercase hex for the key payload, without a 0x prefix".into(),
        ));
    }
    let algorithm = identify(digest_function)?;
    if expected.is_some_and(|prefix| prefix != algorithm) {
        return Err(ParseError::Invalid(
            "Algorithm prefix does not match multihash".into(),
        ));
    }
    use_payload(algorithm, payload)
}

pub(super) fn decode_hex_pairs(pairs: &[[u8; 2]], out: &mut [u8]) {
    debug_assert_eq!(pairs.len(), out.len());
    // ASCII letters set bit 6, decimal digits clear it. After validation,
    // adding nine for a letter maps its low four bits into the range 10..=15.
    let nibble = |byte: u8| (byte & 15) + 9 * (byte >> 6);
    for (&[hi, lo], byte) in pairs.iter().zip(out.iter_mut()) {
        *byte = (nibble(hi) << 4) | nibble(lo);
    }
}

/// Validate small groups before reserving the decoded buffer. The common
/// case vectorizes, while malformed input still identifies its first bad digit.
pub(super) fn checked_hex_pairs(digits: &[u8]) -> Result<&[[u8; 2]], hex::FromHexError> {
    let (pairs, remainder) = digits.as_chunks::<2>();
    if !remainder.is_empty() {
        return Err(hex::FromHexError::OddLength);
    }
    for (group, chunk) in digits.chunks(32).enumerate() {
        if !chunk
            .iter()
            .fold(true, |valid, digit| valid & digit.is_ascii_hexdigit())
        {
            let index = chunk
                .iter()
                .position(|digit| !digit.is_ascii_hexdigit())
                .expect("group contains an invalid hexadecimal digit");
            return Err(hex::FromHexError::InvalidHexCharacter {
                c: char::from(chunk[index]),
                index: group * 32 + index,
            });
        }
    }
    Ok(pairs)
}

/// Value of byte code corresponding to algorithm.
/// See [official multihash table](https://github.com/multiformats/multicodec/blob/master/table.csv)
type DigestFunction = u64;
mod digest_function_public {
    use crate::{Algorithm, error::ParseError, multihash::DigestFunction};
    use std::string::String;
    const ED_25519: DigestFunction = 0xed;
    const SECP_256_K1: DigestFunction = 0xe7;
    // Provisional multicodec for ML‑DSA (Dilithium3) public keys; align with upstream when assigned.
    const ML_DSA_DILITHIUM3_PK: DigestFunction = 0xee;
    const ML_DSA_87_PK: DigestFunction = 0x1212;
    // Iroha private-use multicodec for the Aigis-Sig2-SM3 public key.
    const AIGIS_SIG2_SM3_PK: DigestFunction = 0x300011;
    // Provisional multicodec assignments for TC26 parameter sets; replace with canonical codes once allocated.
    const GOST_3410_2012_256_A: DigestFunction = 0x1200;
    const GOST_3410_2012_256_B: DigestFunction = 0x1201;
    const GOST_3410_2012_256_C: DigestFunction = 0x1202;
    const GOST_3410_2012_512_A: DigestFunction = 0x1203;
    const GOST_3410_2012_512_B: DigestFunction = 0x1204;
    const BLS12_381_G1: DigestFunction = 0xea;
    const BLS12_381_G2: DigestFunction = 0xeb;
    // Provisional multicodec assignment; replace once canonical code is allocated.
    const SM2_PUB: DigestFunction = 0x1306;
    pub fn decode_option(digest_function: DigestFunction) -> Option<Algorithm> {
        Some(match digest_function {
            ED_25519 => Algorithm::Ed25519,
            SECP_256_K1 => Algorithm::Secp256k1,
            BLS12_381_G1 => Algorithm::BlsNormal,
            BLS12_381_G2 => Algorithm::BlsSmall,
            ML_DSA_DILITHIUM3_PK => Algorithm::MlDsa,
            ML_DSA_87_PK => Algorithm::MlDsa87,
            AIGIS_SIG2_SM3_PK => Algorithm::AigisSig2Sm3,
            GOST_3410_2012_256_A => Algorithm::Gost3410_2012_256ParamSetA,
            GOST_3410_2012_256_B => Algorithm::Gost3410_2012_256ParamSetB,
            GOST_3410_2012_256_C => Algorithm::Gost3410_2012_256ParamSetC,
            GOST_3410_2012_512_A => Algorithm::Gost3410_2012_512ParamSetA,
            GOST_3410_2012_512_B => Algorithm::Gost3410_2012_512ParamSetB,
            SM2_PUB => Algorithm::Sm2,
            _ => return None,
        })
    }
    pub fn decode(digest_function: DigestFunction) -> Result<Algorithm, ParseError> {
        decode_option(digest_function)
            .ok_or_else(|| ParseError::Invalid(String::from("No such algorithm")))
    }
    pub fn encode(algorithm: Algorithm) -> u64 {
        match algorithm {
            Algorithm::Ed25519 => ED_25519,
            Algorithm::Secp256k1 => SECP_256_K1,
            Algorithm::MlDsa => ML_DSA_DILITHIUM3_PK,
            Algorithm::MlDsa87 => ML_DSA_87_PK,
            Algorithm::AigisSig2Sm3 => AIGIS_SIG2_SM3_PK,
            Algorithm::Gost3410_2012_256ParamSetA => GOST_3410_2012_256_A,
            Algorithm::Gost3410_2012_256ParamSetB => GOST_3410_2012_256_B,
            Algorithm::Gost3410_2012_256ParamSetC => GOST_3410_2012_256_C,
            Algorithm::Gost3410_2012_512ParamSetA => GOST_3410_2012_512_A,
            Algorithm::Gost3410_2012_512ParamSetB => GOST_3410_2012_512_B,
            Algorithm::BlsNormal => BLS12_381_G1,
            Algorithm::BlsSmall => BLS12_381_G2,
            Algorithm::Sm2 => SM2_PUB,
        }
    }
}
mod digest_function_private {
    use crate::{Algorithm, error::ParseError, multihash::DigestFunction};
    use std::string::String;
    const ED_25519: DigestFunction = 0x1300;
    const SECP_256_K1: DigestFunction = 0x1301;
    // Provisional multicodec for ML‑DSA (Dilithium3) private keys; align with upstream when assigned.
    const ML_DSA_DILITHIUM3_SK: DigestFunction = 0x130b;
    const ML_DSA_87_SK: DigestFunction = 0x1319;
    // Iroha private-use multicodec for the Aigis-Sig2-SM3 private seed.
    const AIGIS_SIG2_SM3_SK: DigestFunction = 0x300012;
    // Provisional multicodec assignments for TC26 private keys.
    const GOST_3410_2012_256_A: DigestFunction = 0x130c;
    const GOST_3410_2012_256_B: DigestFunction = 0x130d;
    const GOST_3410_2012_256_C: DigestFunction = 0x130e;
    const GOST_3410_2012_512_A: DigestFunction = 0x130f;
    const GOST_3410_2012_512_B: DigestFunction = 0x1310;
    const BLS12_381_G1: DigestFunction = 0x1309;
    const BLS12_381_G2: DigestFunction = 0x130a;
    // Provisional multicodec assignment; replace once canonical code is allocated.
    const SM2_PRIV: DigestFunction = 0x1311;
    pub fn decode(digest_function: DigestFunction) -> Result<Algorithm, ParseError> {
        let algorithm = match digest_function {
            ED_25519 => Algorithm::Ed25519,
            SECP_256_K1 => Algorithm::Secp256k1,
            BLS12_381_G1 => Algorithm::BlsNormal,
            BLS12_381_G2 => Algorithm::BlsSmall,
            ML_DSA_DILITHIUM3_SK => Algorithm::MlDsa,
            ML_DSA_87_SK => Algorithm::MlDsa87,
            AIGIS_SIG2_SM3_SK => Algorithm::AigisSig2Sm3,
            GOST_3410_2012_256_A => Algorithm::Gost3410_2012_256ParamSetA,
            GOST_3410_2012_256_B => Algorithm::Gost3410_2012_256ParamSetB,
            GOST_3410_2012_256_C => Algorithm::Gost3410_2012_256ParamSetC,
            GOST_3410_2012_512_A => Algorithm::Gost3410_2012_512ParamSetA,
            GOST_3410_2012_512_B => Algorithm::Gost3410_2012_512ParamSetB,
            SM2_PRIV => Algorithm::Sm2,
            _ => return Err(ParseError::Invalid(String::from("No such algorithm"))),
        };
        Ok(algorithm)
    }
    pub fn encode(algorithm: Algorithm) -> u64 {
        match algorithm {
            Algorithm::Ed25519 => ED_25519,
            Algorithm::Secp256k1 => SECP_256_K1,
            Algorithm::MlDsa => ML_DSA_DILITHIUM3_SK,
            Algorithm::MlDsa87 => ML_DSA_87_SK,
            Algorithm::AigisSig2Sm3 => AIGIS_SIG2_SM3_SK,
            Algorithm::Gost3410_2012_256ParamSetA => GOST_3410_2012_256_A,
            Algorithm::Gost3410_2012_256ParamSetB => GOST_3410_2012_256_B,
            Algorithm::Gost3410_2012_256ParamSetC => GOST_3410_2012_256_C,
            Algorithm::Gost3410_2012_512ParamSetA => GOST_3410_2012_512_A,
            Algorithm::Gost3410_2012_512ParamSetB => GOST_3410_2012_512_B,
            Algorithm::BlsNormal => BLS12_381_G1,
            Algorithm::BlsSmall => BLS12_381_G2,
            Algorithm::Sm2 => SM2_PRIV,
        }
    }
}
fn decode_multihash(bytes: &[u8]) -> Result<(DigestFunction, &[u8]), ParseError> {
    // Parse varint-encoded function code
    let idx_fn_end = bytes
        .iter()
        .enumerate()
        .find(|&(_, &byte)| (byte & 0b1000_0000) == 0)
        .ok_or_else(|| {
            ParseError::Invalid(String::from(
                "Missing or incomplete multihash algorithm header. Copy the full encoded key",
            ))
        })?
        .0;
    let (fn_varint, rest) = bytes.split_at(idx_fn_end + 1);
    let digest_function: u64 = varint::VarUint::new(fn_varint)
        .map_err(|err| ParseError::Invalid(err.to_string()))?
        .try_into()
        .map_err(|err: varint::ConvertError| ParseError::Invalid(err.to_string()))?;
    // Parse varint-encoded digest length
    let idx_len_end = rest
        .iter()
        .enumerate()
        .find(|&(_, &byte)| (byte & 0b1000_0000) == 0)
        .ok_or_else(|| {
            ParseError::Invalid(String::from("Missing key length in the multihash header"))
        })?
        .0;
    let (len_varint, payload) = rest.split_at(idx_len_end + 1);
    let digest_size: u64 = varint::VarUint::new(len_varint)
        .map_err(|err| ParseError::Invalid(err.to_string()))?
        .try_into()
        .map_err(|err: varint::ConvertError| ParseError::Invalid(err.to_string()))?;
    if payload.len() as u64 != digest_size {
        let reason = if (payload.len() as u64) < digest_size {
            "Key payload is shorter than the length declared in the multihash header"
        } else {
            "Key payload is longer than the length declared in the multihash header"
        };
        return Err(ParseError::Invalid(reason.into()));
    }
    Ok((digest_function, payload))
}
#[cfg(test)]
pub(super) fn encode_public_key_prefixed(algorithm: Algorithm, payload: &[u8]) -> String {
    encode_public_key_parts(algorithm, true, [payload]).unwrap()
}

#[cfg(test)]
pub(super) fn encode_private_key_prefixed(algorithm: Algorithm, payload: &[u8]) -> String {
    encode_private_key_parts(algorithm, true, [payload]).unwrap()
}

#[cfg(test)]
mod tests {
    fn encode_private_key_string(algorithm: Algorithm, payload: &[u8]) -> String {
        encode_private_key_parts(algorithm, false, [payload]).unwrap()
    }

    #[test]
    fn hexadecimal_writers_match_all_octets_across_chunk_boundaries() {
        struct Hex<'a>(&'a [u8]);
        impl core::fmt::Display for Hex<'_> {
            fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
                fmt_upper_hex(self.0, f)
            }
        }
        struct Fail;
        impl core::fmt::Write for Fail {
            fn write_str(&mut self, _: &str) -> core::fmt::Result {
                Err(core::fmt::Error)
            }
        }
        use core::fmt::Write as _;
        let bytes: Vec<u8> = (0..=255).collect();
        for len in [0, 1, 63, 64, 65, 127, 128, 129, 255, 256] {
            let expected = hex::encode_upper(&bytes[..len]);
            assert_eq!(Hex(&bytes[..len]).to_string(), expected);
            let mut out = vec![0; 2 * len];
            upper_hex_into(&bytes[..len], &mut out);
            assert_eq!(out, expected.as_bytes());
            let mut decoded = vec![0; len];
            decode_hex_pairs(checked_hex_pairs(&out).unwrap(), &mut decoded);
            assert_eq!(decoded, bytes[..len]);
        }
        assert!(write!(Fail, "{}", Hex(&bytes)).is_err());
        assert_eq!(multihash_hex_len(0, usize::MAX), None);
    }

    fn copy_payload(
        algorithm: Algorithm,
        payload: &[u8],
    ) -> Result<(Algorithm, Vec<u8>), ParseError> {
        Ok((algorithm, payload.to_vec()))
    }

    fn decode_public_key_str(s: &str) -> Result<(Algorithm, Vec<u8>), ParseError> {
        with_public_key_str(s, copy_payload)
    }

    fn decode_private_key_str(s: &str) -> Result<(Algorithm, Vec<u8>), ParseError> {
        with_private_key_str(s, copy_payload)
    }

    #[test]
    fn key_text_rejects_bad_digits_before_reserving_payload_storage() {
        let malformed = format!("!0{}", "00".repeat(32_768));
        let result = with_key_str(
            &malformed,
            digest_function_private::decode,
            |_| -> Vec<u8> { panic!("invalid hex must not reserve a decode buffer") },
            |_, _| Ok(()),
        );
        assert!(matches!(result, Err(ParseError::Invalid(message))
            if message == "Key contains a non-hexadecimal character at byte 0"));
    }

    #[test]
    fn key_text_errors_explain_the_format_without_echoing_any_input() {
        type Decoder = fn(&str) -> Result<(Algorithm, Vec<u8>), ParseError>;
        let decoders: [(&str, Decoder); 2] = [
            ("ed0120", decode_public_key_str),
            ("802620", decode_private_key_str),
        ];
        for (header, decode) in decoders {
            for (input, reason) in [
                ("sensitive-prefix:00".to_owned(), "algorithm prefix"),
                (format!("{header}CAFEBABE1"), "odd number"),
                (format!("{header}CAFE BABE"), "whitespace"),
                (format!("{header}CAFE!C0D"), "non-hexadecimal"),
                (format!("{header}CAFEBABE"), "shorter"),
                (format!("{header}{}", "CAFEBABE".repeat(9)), "longer"),
                (format!("{header}{}", "cafebabe".repeat(8)), "uppercase hex"),
            ] {
                let message = decode(&input).unwrap_err().to_string();
                assert!(message.contains(reason), "{message}");
                assert!(!message.contains("sensitive-prefix"));
                assert!(!message.to_ascii_lowercase().contains("cafe"));
            }
        }
    }

    #[test]
    fn key_text_decodes_every_payload_byte_on_both_key_paths() {
        let payload: Vec<_> = (0..=u8::MAX).collect();
        let public = encode_public_key_prefixed(Algorithm::Sm2, &payload);
        let private = encode_private_key_prefixed(Algorithm::Sm2, &payload);
        assert_eq!(decode_public_key_str(&public).unwrap().1, payload);
        assert_eq!(decode_private_key_str(&private).unwrap().1, payload);
    }

    #[test]
    fn hex_pairs_match_the_reference_for_every_digit_and_first_error_offset() {
        let mut digits = [b'A'; 70];
        for index in [0, 1, 15, 16, 31, 32, 63, 64, 68, 69] {
            for digit in 0..=u8::MAX {
                digits[index] = digit;
                assert_eq!(
                    checked_hex_pairs(&digits).map(|_| ()),
                    hex::decode(digits).map(|_| ())
                );
            }
            digits[index] = b'0';
        }
        digits[31] = 0xff;
        digits[33] = b'!';
        for end in 0..=digits.len() {
            assert_eq!(
                checked_hex_pairs(&digits[..end]).map(|_| ()),
                hex::decode(&digits[..end]).map(|_| ())
            );
        }
    }

    #[test]
    fn canonical_key_text_checks_header_and_payload_case_at_varint_boundaries() {
        for len in [0, 10, 127, 128, 138, 255, 16_384] {
            let payload = vec![0xAF; len];
            for (alg, text) in [
                (
                    Algorithm::Sm2,
                    encode_public_key_prefixed(Algorithm::Sm2, &payload),
                ),
                (
                    Algorithm::Ed25519,
                    encode_public_key_prefixed(Algorithm::Ed25519, &payload),
                ),
            ] {
                let bare = text.split_once(':').unwrap().1;
                for input in [bare, text.as_str()] {
                    assert_eq!(
                        decode_public_key_str(input).unwrap(),
                        (alg, payload.clone())
                    );
                }
                let header = bare.len() - 2 * len;
                for i in [0, header - 1, header, bare.len().saturating_sub(1)] {
                    if bare.as_bytes().get(i).is_some_and(u8::is_ascii_alphabetic) {
                        let mut wrong = bare.as_bytes().to_vec();
                        wrong[i] ^= 0x20;
                        assert!(
                            decode_public_key_str(std::str::from_utf8(&wrong).unwrap()).is_err()
                        );
                    }
                }
                for wrong in [
                    format!("0X{bare}"),
                    format!("0x{bare}"),
                    format!("ml-dsa:{bare}"),
                ] {
                    assert!(decode_public_key_str(&wrong).is_err());
                }
            }
        }
    }

    #[test]
    fn all_canonical_multihash_identities_round_trip_without_backend_selection() {
        let bytes = [0x53; 32];
        for &algorithm in Algorithm::ALL {
            let public = encode_public_key_prefixed(algorithm, &bytes);
            assert_eq!(
                decode_public_key_str(&public).unwrap(),
                (algorithm, bytes.to_vec())
            );
            let bare = public.split_once(':').unwrap().1;
            let decoded = decode_public_key_str_borrowed(bare).unwrap();
            assert_eq!(decoded.algorithm, algorithm);
            let private = encode_private_key_prefixed(algorithm, &bytes);
            assert_eq!(
                decode_private_key_str(&private).unwrap(),
                (algorithm, bytes.to_vec())
            );
        }
    }

    use super::*;
    use crate::hex_decode;
    #[cfg(feature = "sm")]
    use crate::sm::encode_sm2_public_key_payload;
    #[test]
    fn segmented_prefixed_hex_matches_contiguous_bytes_at_varint_boundaries() {
        for len in [0, 1, 127, 128, 16_383, 16_384] {
            let payload: Vec<u8> = (0..len).map(|i| (i % 256) as u8).collect();
            let (left, right) = payload.split_at(len / 2);
            let algorithm = Algorithm::Sm2;
            let prefixed = encode_public_key_parts(algorithm, true, [left, &[], right]).unwrap();
            let bare = encode_public_key_parts(algorithm, false, [&payload]).unwrap();
            assert_eq!(prefixed, format!("sm2:{bare}"));
            assert_eq!(prefixed.capacity(), prefixed.len());
            assert_eq!(
                encode_private_key_prefixed(algorithm, &payload),
                format!("sm2:{}", encode_private_key_string(algorithm, &payload))
            );
        }
    }
    #[test]
    fn public_key_string_encoding_is_canonical() {
        let algorithm = Algorithm::Ed25519;
        let payload =
            hex_decode("1509A611AD6D97B01D871E58ED00C8FD7C3917B6CA61A8C2833A19E000AAC2E4").unwrap();
        assert_eq!(
            encode_public_key_parts(algorithm, false, [&payload]).unwrap(),
            "ed01201509A611AD6D97B01D871E58ED00C8FD7C3917B6CA61A8C2833A19E000AAC2E4"
        );
    }
    #[test]
    fn borrowed_public_key_decoder_matches_owned_and_rejects_noncanonical_text() {
        let encoded = "ed01201509A611AD6D97B01D871E58ED00C8FD7C3917B6CA61A8C2833A19E000AAC2E4";
        let borrowed = decode_public_key_str_borrowed(encoded).expect("borrowed decode");
        let (algorithm, payload) = decode_public_key_str(encoded).expect("owned decode");
        assert_eq!(borrowed.algorithm, algorithm);
        assert_eq!(
            borrowed.payload_hex,
            "1509A611AD6D97B01D871E58ED00C8FD7C3917B6CA61A8C2833A19E000AAC2E4"
        );
        assert_eq!(hex::encode_upper(payload), borrowed.payload_hex);
        for invalid in [
            "ED01201509A611AD6D97B01D871E58ED00C8FD7C3917B6CA61A8C2833A19E000AAC2E4",
            "ed8120001509A611AD6D97B01D871E58ED00C8FD7C3917B6CA61A8C2833A19E000AAC2E4",
            "ed01201509a611AD6D97B01D871E58ED00C8FD7C3917B6CA61A8C2833A19E000AAC2E4",
            "ed25519:ed01201509A611AD6D97B01D871E58ED00C8FD7C3917B6CA61A8C2833A19E000AAC2E4",
            "secp256k1:ed01201509A611AD6D97B01D871E58ED00C8FD7C3917B6CA61A8C2833A19E000AAC2E4",
        ] {
            assert!(decode_public_key_str_borrowed(invalid).is_none());
        }
    }
    #[cfg(feature = "sm")]
    #[test]
    fn test_encode_sm2_public_key() {
        let algorithm = Algorithm::Sm2;
        let distid = "ALICE123@YAHOO.COM";
        let sec1 = hex_decode("040AE4C7798AA0F119471BEE11825BE46202BB79E2A5844495E97C04FF4DF2548A7C0240F88F1CD4E16352A73C17B7F16F07353E53A176D684A9FE0C6BB798E857").unwrap();
        let payload = encode_sm2_public_key_payload(distid, &sec1).expect("sm2 payload");
        assert_eq!(
            encode_public_key_parts(algorithm, false, [&payload]).unwrap(),
            "8626550012414C494345313233405941484F4F2E434F4D040AE4C7798AA0F119471BEE11825BE46202BB79E2A5844495E97C04FF4DF2548A7C0240F88F1CD4E16352A73C17B7F16F07353E53A176D684A9FE0C6BB798E857"
        );
    }
    #[test]
    fn test_decode_public_key() {
        let algorithm = Algorithm::Ed25519;
        let payload =
            hex_decode("1509A611AD6D97B01D871E58ED00C8FD7C3917B6CA61A8C2833A19E000AAC2E4").unwrap();
        let multihash =
            hex_decode("ed01201509A611AD6D97B01D871E58ED00C8FD7C3917B6CA61A8C2833A19E000AAC2E4")
                .unwrap();
        assert_eq!(
            decode_multihash(&multihash).unwrap(),
            (
                digest_function_public::encode(algorithm),
                payload.as_slice()
            )
        );
    }
    #[test]
    fn multihash_decoder_borrows_payload() {
        let payload = [1_u8, 2, 3, 4];
        let encoded = hex_decode("ed010401020304").expect("fixture");
        let (_, decoded) = decode_multihash(&encoded).expect("decode multihash");
        assert_eq!(decoded, payload);
        assert_eq!(
            decoded.as_ptr(),
            encoded[encoded.len() - payload.len()..].as_ptr()
        );
    }
    #[test]
    fn multihash_decoder_rejects_truncated_input() {
        assert!(decode_multihash(&[]).is_err());
        assert!(decode_multihash(&[0x01]).is_err());
    }
    #[test]
    fn decode_public_key_str_rejects_non_canonical_hex() {
        let canonical = "ed01201509A611AD6D97B01D871E58ED00C8FD7C3917B6CA61A8C2833A19E000AAC2E4";
        let lower = canonical.to_lowercase();
        assert!(decode_public_key_str(&lower).is_err());
        let upper = canonical.to_uppercase();
        assert!(decode_public_key_str(&upper).is_err());
        let prefixed = format!("0x{canonical}");
        assert!(decode_public_key_str(&prefixed).is_err());
    }
    #[test]
    fn borrowed_public_key_hex_rejects_truncated_or_extended_literals() {
        let canonical = "ed01201509A611AD6D97B01D871E58ED00C8FD7C3917B6CA61A8C2833A19E000AAC2E4";
        let decoded = decode_public_key_str_borrowed(canonical).expect("canonical public key");
        assert_eq!(decoded.algorithm, Algorithm::Ed25519);
        assert_eq!(decoded.payload_hex, &canonical[6..]);
        for length in 0..canonical.len() {
            assert!(
                decode_public_key_str_borrowed(&canonical[..length]).is_none(),
                "truncated literal of {length} bytes"
            );
        }
        for suffix in ["0", "00"] {
            assert!(decode_public_key_str_borrowed(&format!("{canonical}{suffix}")).is_none());
        }
    }
    #[test]
    fn decode_private_key_str_rejects_non_canonical_hex() {
        let canonical = "8026208F4C15E5D664DA3F13778801D23D4E89B76E94C1B94B389544168B6CB894F84F";
        let lower = canonical.to_lowercase();
        assert!(decode_private_key_str(&lower).is_err());
    }
    #[test]
    fn private_key_prefixed_string_roundtrip() {
        let algorithm = Algorithm::Ed25519;
        let payload =
            hex_decode("8F4C15E5D664DA3F13778801D23D4E89B76E94C1B94B389544168B6CB894F84F").unwrap();
        let encoded = encode_private_key_prefixed(algorithm, &payload);
        assert_eq!(
            encoded,
            "ed25519:8026208F4C15E5D664DA3F13778801D23D4E89B76E94C1B94B389544168B6CB894F84F"
        );
        assert_eq!(
            decode_private_key_str(&encoded).unwrap(),
            (algorithm, payload)
        );
    }
    #[test]
    fn decode_public_key_str_rejects_non_canonical_varint() {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&[0xed, 0x01]);
        bytes.extend_from_slice(&[0xa0, 0x00]);
        bytes.extend_from_slice(&[0u8; 32]);
        let input = hex::encode(bytes);
        assert!(decode_public_key_str(&input).is_err());
    }
    #[test]
    fn private_key_string_encoding_is_canonical() {
        let algorithm = Algorithm::Ed25519;
        let payload =
            hex_decode("8F4C15E5D664DA3F13778801D23D4E89B76E94C1B94B389544168B6CB894F84F").unwrap();
        assert_eq!(
            encode_private_key_string(algorithm, &payload),
            "8026208F4C15E5D664DA3F13778801D23D4E89B76E94C1B94B389544168B6CB894F84F"
        );
    }
    #[test]
    fn test_decode_private_key() {
        let algorithm = Algorithm::Ed25519;
        let payload =
            hex_decode("8F4C15E5D664DA3F13778801D23D4E89B76E94C1B94B389544168B6CB894F84F").unwrap();
        let multihash =
            hex_decode("8026208F4C15E5D664DA3F13778801D23D4E89B76E94C1B94B389544168B6CB894F84F")
                .unwrap();
        assert_eq!(
            decode_multihash(&multihash).unwrap(),
            (
                digest_function_private::encode(algorithm),
                payload.as_slice()
            )
        );
    }
    #[cfg(feature = "gost")]
    #[test]
    fn test_gost_public_key_multihash_roundtrip() {
        let cases = [
            (Algorithm::Gost3410_2012_256ParamSetA, 32usize),
            (Algorithm::Gost3410_2012_256ParamSetB, 32),
            (Algorithm::Gost3410_2012_256ParamSetC, 32),
            (Algorithm::Gost3410_2012_512ParamSetA, 64),
            (Algorithm::Gost3410_2012_512ParamSetB, 64),
        ];
        for (index, (algorithm, len)) in cases.into_iter().enumerate() {
            let mut payload = vec![0u8; len];
            for (offset, byte) in payload.iter_mut().enumerate() {
                *byte = u8::try_from((index + offset) % 256).expect("value fits into u8");
            }
            let encoded = encode_public_key_prefixed(algorithm, &payload);
            let (decoded_alg, decoded_payload) =
                decode_public_key_str(&encoded).expect("decode public key");
            assert_eq!(algorithm, decoded_alg);
            assert_eq!(payload, decoded_payload);
        }
    }
    #[cfg(feature = "gost")]
    #[test]
    fn test_gost_private_key_multihash_roundtrip() {
        let cases = [
            (Algorithm::Gost3410_2012_256ParamSetA, 32usize),
            (Algorithm::Gost3410_2012_256ParamSetB, 32),
            (Algorithm::Gost3410_2012_256ParamSetC, 32),
            (Algorithm::Gost3410_2012_512ParamSetA, 64),
            (Algorithm::Gost3410_2012_512ParamSetB, 64),
        ];
        for (index, (algorithm, len)) in cases.into_iter().enumerate() {
            let mut payload = vec![0u8; len];
            for (offset, byte) in payload.iter_mut().enumerate() {
                *byte = u8::try_from((index * 3 + offset) % 256).expect("value fits into u8");
            }
            let encoded = encode_private_key_prefixed(algorithm, &payload);
            let (decoded_alg, decoded_payload) =
                decode_private_key_str(&encoded).expect("decode private key");
            assert_eq!(algorithm, decoded_alg);
            assert_eq!(payload, decoded_payload);
        }
    }
    #[cfg(feature = "sm")]
    #[test]
    fn test_sm2_public_key_multihash_roundtrip() {
        let algorithm = Algorithm::Sm2;
        let distid = "sm2-multihash-test";
        let mut sec1 = vec![0u8; 65];
        for (idx, byte) in sec1.iter_mut().enumerate() {
            *byte = u8::try_from(idx % 256).expect("value fits into u8");
        }
        let payload =
            crate::sm::encode_sm2_public_key_payload(distid, &sec1).expect("encode SM2 payload");
        let encoded = encode_public_key_prefixed(algorithm, &payload);
        let (decoded_alg, decoded_payload) =
            decode_public_key_str(&encoded).expect("decode sm2 pk");
        assert_eq!(decoded_alg, algorithm);
        assert_eq!(decoded_payload, payload);
    }
}
