//! Base58 text of Solana's accounts, hashes and transaction ids.

/// Digits of Solana's base58, without `0`, `O`, `I` and `l`.
const DIGITS: &[u8; 58] = b"123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";
/// Digits of the largest 32-byte value.
const MAX_DIGITS: usize = 44;

/// The base58 text of `value`. Every leading zero byte is one leading `1`.
#[must_use]
pub fn encode<const N: usize>(value: &[u8; N]) -> String {
    let zeros = value.iter().take_while(|byte| **byte == 0).count();
    // A digit holds more than 5.8 bits.
    let mut digits = Vec::with_capacity(N * 7 / 5);
    let mut rest = *value;
    while rest != [0; N] {
        let remainder = rest.iter_mut().fold(0_u32, |remainder, byte| {
            let current = (remainder << 8) | u32::from(*byte);
            *byte = u8::try_from(current / 58).expect("a remainder is below 58");
            current % 58
        });
        digits.push(DIGITS[remainder as usize]);
    }
    digits.extend(core::iter::repeat_n(DIGITS[0], zeros));
    digits.into_iter().rev().map(char::from).collect()
}

/// The 32 bytes that `text` names, or `None` unless `text` is what [`encode`] writes.
#[must_use]
pub fn decode(text: &str) -> Option<[u8; 32]> {
    if text.len() > MAX_DIGITS {
        return None;
    }
    let mut value = [0_u8; 32];
    for digit in text.bytes() {
        let digit = DIGITS.iter().position(|known| *known == digit)?;
        let carry = value
            .iter_mut()
            .rev()
            .fold(u32::try_from(digit).ok()?, |carry, byte| {
                let current = u32::from(*byte) * 58 + carry;
                *byte = current.to_le_bytes()[0];
                current >> 8
            });
        if carry != 0 {
            return None;
        }
    }
    (encode(&value) == text).then_some(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_accounts_have_their_published_text() {
        assert_eq!(encode(&[0; 32]), "1".repeat(32));
        // The token program, as its published source declares it.
        let token = [
            6, 221, 246, 225, 215, 101, 161, 147, 217, 203, 225, 70, 206, 235, 121, 172, 28, 180,
            133, 237, 95, 91, 55, 145, 58, 140, 245, 133, 126, 255, 0, 169,
        ];
        let text = "TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA";
        assert_eq!(encode(&token), text);
        assert_eq!(decode(text), Some(token));
    }

    #[test]
    fn every_value_round_trips() {
        for (first, fill) in [(0, 0), (0, 1), (0, 255), (1, 0), (57, 58), (255, 255)] {
            for zeros in [0, 1, 31, 32] {
                let mut value = [fill; 32];
                value[0] = first;
                value[..zeros].fill(0);
                assert_eq!(decode(&encode(&value)), Some(value));
            }
        }
    }

    #[test]
    fn other_text_is_refused() {
        let largest = encode(&[255; 32]);
        assert_eq!(largest.len(), MAX_DIGITS);
        let above = format!("{}{}", &largest[..43], "z");
        let ones = "1".repeat(32);
        for text in [
            "",
            "1",
            &ones[1..],
            &format!("{ones}1"),
            &format!("{}0", &ones[1..]),
            &format!("{}l", &ones[1..]),
            &format!(" {ones}"),
            &format!("1{largest}"),
            &above,
            &"z".repeat(44),
        ] {
            assert_eq!(decode(text), None, "{text}");
        }
    }
}
