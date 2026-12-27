//! Operating-system randomness for identifiers and challenges.
use rand::TryRng as _;
use std::io;

/// Fresh random bytes for a session ID, channel ID, nonce or label.
pub(crate) fn digest() -> io::Result<[u8; 32]> {
    let mut bytes = [0; 32];
    rand::rngs::SysRng
        .try_fill_bytes(&mut bytes)
        .map_err(|_| io::Error::other("operating-system randomness is unavailable"))?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    #[test]
    fn digests_differ() {
        let first = super::digest().expect("randomness");
        assert_ne!(first, [0; 32]);
        assert_ne!(first, super::digest().expect("randomness"));
    }
}
