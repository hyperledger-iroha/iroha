//! Test fixture: an instruction whose canonical frame breaks the limits it sets itself.

/// One `InstructionBox` base64 JSON literal whose canonical frame carries a single forged
/// length. `norito::decode_canonical` installs limits derived from the frame itself and
/// retires them before it returns, so the refusal is a property of these bytes alone. The
/// returned error names a sequence, field, element or allocation limit whose value is exactly
/// the frame's own canonical ceiling (`norito::canonical_decode_limits(frame length)`).
pub(crate) fn self_limited_instruction_json() -> (String, norito::core::DecodeResourceError) {
    use base64::Engine as _;
    use iroha_data_model::prelude::{InstructionBox, Level, Log};
    let instruction = InstructionBox::from(Log::new(Level::INFO, "a".repeat(48)));
    let frame = norito::encode_canonical(&instruction).expect("canonical instruction frame");
    // Header: magic 4, major 1, minor 1, schema 16, compression 1, length 8, checksum 8, flags 1.
    let length = u64::from_le_bytes(frame[23..31].try_into().unwrap());
    let start = frame.len() - usize::try_from(length).unwrap();
    for position in start..frame.len() {
        for value in [0xff_u8, 0x7f] {
            let mut forged = frame.clone();
            if forged[position] == value {
                continue;
            }
            forged[position] = value;
            let checksum = norito::core::hardware_crc64(&forged[start..]);
            forged[31..39].copy_from_slice(&checksum.to_le_bytes());
            let Err(error) = norito::decode_canonical::<InstructionBox>(&forged) else {
                continue;
            };
            // Only a limit equal to the frame's own canonical ceiling counts. The configured
            // archive cap is not a frame-derived limit, and the header length is not forged here.
            let own = norito::canonical_decode_limits(forged.len());
            let ceiling = |limit: usize| u64::try_from(limit).unwrap_or(u64::MAX);
            let frame_derived = match error.decode_resource_error() {
                Some(norito::core::DecodeResourceError::SequenceLengthExceeded {
                    limit, ..
                }) => limit == ceiling(own.max_sequence_elements()),
                Some(norito::core::DecodeResourceError::FieldLengthExceeded { limit, .. }) => {
                    limit == ceiling(own.max_field_bytes())
                }
                Some(norito::core::DecodeResourceError::TotalElementsExceeded {
                    limit, ..
                }) => limit == ceiling(own.max_total_elements()),
                Some(norito::core::DecodeResourceError::TotalAllocationExceeded {
                    limit, ..
                }) => limit == ceiling(own.max_total_allocated_bytes()),
                _ => false,
            };
            if frame_derived {
                let literal = format!(
                    "\"{}\"",
                    base64::engine::general_purpose::STANDARD.encode(&forged)
                );
                let resource = error.decode_resource_error().expect("frame-derived limit");
                return (literal, resource);
            }
        }
    }
    panic!("no single forged length breaks the frame's own decode limits");
}
