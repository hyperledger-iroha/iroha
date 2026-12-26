//! Shared bounds for the handoff, recipient inventory and local journal.

use std::io;

use norito::core::{Header, WireLayout, max_archive_len, payload_padding_for_layout};

/// Maximum complete canonical Norito frame, including the compact layout's padding.
#[must_use]
pub fn frame_limit<T>() -> usize {
    let framing = Header::SIZE + payload_padding_for_layout::<T>(WireLayout::Compact);
    usize::try_from(max_archive_len())
        .unwrap_or(usize::MAX)
        .saturating_add(framing)
}

/// Bound an encoded frame before committing it or allocating a read buffer.
///
/// # Errors
/// Rejects a size outside the canonical Norito decoder's limit.
pub fn check_size<T>(length: u64) -> io::Result<()> {
    if length > frame_limit::<T>() as u64 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "custody frame exceeds the Norito archive limit",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custody_bound_includes_the_exact_frame() {
        let limit = frame_limit::<super::super::Table>() as u64;
        check_size::<super::super::Table>(limit).unwrap();
        assert!(check_size::<super::super::Table>(limit + 1).is_err());
    }
}
