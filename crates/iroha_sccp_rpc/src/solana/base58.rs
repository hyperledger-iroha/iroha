//! Base58, the text form of Solana keys, hashes and instruction data.

const ALPHABET: &[u8; 58] = b"123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";
/// Longest accepted text. Decoding takes quadratic time, and a Solana transaction holds fewer
/// bytes than this many digits.
const MAX_DIGITS: usize = 2_048;

/// The base58 text of `bytes`.
#[must_use]
pub fn encode(bytes: &[u8]) -> String {
    let zeros = bytes.iter().take_while(|byte| **byte == 0).count();
    // Digits of the number, the lowest first.
    let mut digits: Vec<u8> = Vec::with_capacity(bytes.len() * 7 / 5 + 1);
    for byte in &bytes[zeros..] {
        let mut carry = u32::from(*byte);
        for digit in &mut digits {
            carry += u32::from(*digit) << 8;
            *digit = u8::try_from(carry % 58).expect("a base58 digit");
            carry /= 58;
        }
        while carry != 0 {
            digits.push(u8::try_from(carry % 58).expect("a base58 digit"));
            carry /= 58;
        }
    }
    std::iter::repeat_n(0, zeros)
        .chain(digits.into_iter().rev())
        .map(|digit| char::from(ALPHABET[usize::from(digit)]))
        .collect()
}

/// The bytes of base58 `text`, or `None` for other text or one of over 2,048 digits.
#[must_use]
pub fn decode(text: &str) -> Option<Vec<u8>> {
    if text.len() > MAX_DIGITS {
        return None;
    }
    let zeros = text.bytes().take_while(|digit| *digit == b'1').count();
    // Bytes of the number, the lowest first.
    let mut bytes: Vec<u8> = Vec::with_capacity(text.len());
    for digit in text.bytes().skip(zeros) {
        let mut carry = u32::try_from(ALPHABET.iter().position(|known| *known == digit)?).ok()?;
        for byte in &mut bytes {
            carry += u32::from(*byte) * 58;
            *byte = u8::try_from(carry & 0xff).expect("a byte");
            carry >>= 8;
        }
        while carry != 0 {
            bytes.push(u8::try_from(carry & 0xff).expect("a byte"));
            carry >>= 8;
        }
    }
    bytes.extend(std::iter::repeat_n(0, zeros));
    bytes.reverse();
    Some(bytes)
}

/// The 32-byte key or hash of base58 `text`.
#[must_use]
pub fn decode_key(text: &str) -> Option<[u8; 32]> {
    decode(text)?.try_into().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_keys_round_trip() {
        for (text, bytes) in [
            (
                "4uhcVJyU9pJkvQyS88uRDiswHXSCkY3zQawwpjk2NsNY",
                "3a132ece10305ec1830725502fa2b7e7eb8157e9123d4c1f654a71787161dc21",
            ),
            (
                "11111111111111111111111111111111",
                "0000000000000000000000000000000000000000000000000000000000000000",
            ),
            (
                "SysvarRecentB1ockHashes11111111111111111111",
                "06a7d517192c568ee08a845f73d29788cf035c3145b21ab344d8062ea9400000",
            ),
        ] {
            let key = <[u8; 32]>::try_from(hex::decode(bytes).expect("hex")).expect("32 bytes");
            assert_eq!(encode(&key), text);
            assert_eq!(decode_key(text), Some(key));
        }
        assert_eq!(decode("2Lvj"), Some(vec![4, 0, 0]));
        for bytes in [&[][..], &[0], &[0, 0, 1], &[255; 64], &[0, 58, 0]] {
            assert_eq!(decode(&encode(bytes)).as_deref(), Some(bytes));
        }
    }

    #[test]
    fn other_text_is_refused() {
        for text in ["0", "O", "I", "l", " 1", "é", "abc+"] {
            assert_eq!(decode(text), None, "{text}");
        }
        assert_eq!(decode_key("2"), None);
        assert_eq!(decode(&"1".repeat(MAX_DIGITS)), Some(vec![0; MAX_DIGITS]));
        assert_eq!(decode(&"1".repeat(MAX_DIGITS + 1)), None);
    }
}
