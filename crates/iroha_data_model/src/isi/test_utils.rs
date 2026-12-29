//! Shared assertions for instruction wire-format tests.

/// Assert that a value consumes and roundtrips through its full bare Norito payload.
pub(super) fn assert_slice_roundtrip<T>(value: T)
where
    T: PartialEq + core::fmt::Debug + norito::codec::Encode,
    for<'a> T: norito::core::DecodeFromSlice<'a>,
{
    let bytes = value.encode();
    let (decoded, used) = T::decode_from_slice(&bytes).expect("decode from slice");
    assert_eq!(used, bytes.len());
    assert_eq!(decoded, value);
}

/// Assert a bare Norito roundtrip while retaining a stable case label in failures.
pub(super) fn assert_slice_roundtrip_named<T>(wire_id: &str, value: T)
where
    T: PartialEq + core::fmt::Debug + norito::codec::Encode,
    for<'a> T: norito::core::DecodeFromSlice<'a>,
{
    let bytes = value.encode();
    let (decoded, used) = T::decode_from_slice(&bytes).expect("decode from slice");
    assert_eq!(used, bytes.len(), "{wire_id} consumed payload length");
    assert_eq!(decoded, value, "{wire_id} direct slice roundtrip");
}

/// Assert that an instruction registry decodes a value under its Rust type name.
pub(super) fn assert_registry_decodes<T>(registry: &super::InstructionRegistry, value: T)
where
    T: super::Instruction + norito::codec::Encode + 'static + norito::core::NoritoSerialize,
    for<'de> T: norito::core::NoritoDeserialize<'de>,
{
    assert_registry_decodes_named(registry, core::any::type_name::<T>(), value);
}

/// Assert that an instruction registry decodes a stable wire identifier and payload.
pub(super) fn assert_registry_decodes_named<T>(
    registry: &super::InstructionRegistry,
    wire_id: &str,
    value: T,
) where
    T: super::Instruction + norito::codec::Encode + 'static + norito::core::NoritoSerialize,
    for<'de> T: norito::core::NoritoDeserialize<'de>,
{
    let (payload, flags) = norito::codec::encode_with_header_flags(&value);
    let framed = norito::core::frame_bare_with_header_flags::<T>(&payload, flags)
        .expect("frame instruction");
    let decoded = super::InstructionRegistry::decode(registry, wire_id, &framed)
        .unwrap_or_else(|| panic!("instruction `{wire_id}` is not registered"))
        .unwrap_or_else(|error| panic!("decode instruction `{wire_id}`: {error}"));
    assert_eq!(super::Instruction::dyn_encode(&*decoded), payload);
}
