//! Compare fixed-width slices against the ordinary element iterator.

use super::*;

struct Single<'a, T>(&'a [T]);

impl<T: SerializePayload> SerializePayload for Single<'_, T> {
    fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
        write_element_sequence::<T, _>(writer, self.0.iter())
    }
}

const LAYOUTS: [u8; 3] = [0, header_flags::COMPACT_LEN, DENSE_LAYOUT_CODE];

fn check<T: SerializePayload>(items: Vec<T>)
where
    Vec<T>: NoritoSerialize + for<'a> NoritoDeserialize<'a>,
{
    for flags in LAYOUTS {
        let _layout = DecodeFlagsGuard::enter(flags);
        let (expected, code) = encode_bare_with_flags(&Single(&items)).unwrap();
        let mut slice = Vec::new();
        write_element_slice(&mut Encoder::for_buffer(&mut slice), &items).unwrap();
        assert_eq!(slice, expected);
        assert_eq!(encoded_payload_len(&items).unwrap(), expected.len());
        let frame = frame_bare_with_header_flags::<Vec<T>>(&expected, code).unwrap();
        assert_eq!(to_bytes(&items).unwrap(), frame);
        let mut stream = Vec::new();
        write_frame_to_writer(&items, &mut stream).unwrap();
        assert_eq!(stream, frame);
        let (result, exact) = compare_payload(&items, &expected);
        exact.finish_exact(result).unwrap();
        // Compare bytes so NaNs and signed zeros retain their exact bits.
        let decoded = crate::decode_from_bytes::<Vec<T>>(&frame).unwrap();
        let _layout = DecodeFlagsGuard::enter(flags);
        assert_eq!(
            encode_bare_with_flags(&Single(&decoded)).unwrap().0,
            expected
        );
    }
}

#[test]
fn scalar_slices_keep_the_element_framing_and_bits() {
    assert_eq!(
        encode_bare_with_flags(&vec![0x0102_u16, 0xabcd]).unwrap(),
        (
            vec![2, 0, 0, 0, 0, 0, 0, 0, 2, 2, 1, 2, 0xcd, 0xab],
            header_flags::COMPACT_LEN
        )
    );
    for count in [0, 1, 2, 15, 16, 17, 127, 128, 129, 409, 410, 1025] {
        check((0..count).map(|i| 0xabcd_0000_u32 + i).collect());
    }
    check([i8::MIN, 0, i8::MAX].repeat(200));
    check([0x1234_u16, u16::MAX].repeat(400));
    check([i16::MIN, 0, i16::MAX].repeat(200));
    check([i32::MIN, 0, i32::MAX].repeat(200));
    check([0x0102_0304_0506_0708_u64, u64::MAX].repeat(200));
    check([i64::MIN, 0, i64::MAX].repeat(200));
    check([0, 1, u128::MAX].repeat(100));
    check([i128::MIN, 0, i128::MAX].repeat(100));
    check([f32::from_bits(0xffc0_1234), -0.0, f32::INFINITY].repeat(200));
    check([f64::from_bits(0x7ff0_0000_0000_0001), -0.0].repeat(200));
}

#[test]
fn nested_slices_preserve_replay_and_depth() {
    let mut held = Vec::new();
    for _ in 0..MAX_VALUE_NESTING_DEPTH {
        held.push(EncodeValueDepthGuard::enter().unwrap());
    }
    for flags in LAYOUTS {
        let _layout = DecodeFlagsGuard::enter(flags);
        // The immutable stream stages a short child but streams a large one.
        for len in [16, 1024] {
            let values = vec![0xaabb_u16; len];
            let expected = encode_bare_with_flags(&(Single(&values), 7_u64)).unwrap().0;
            let nested = (values, 7_u64);
            let source = RepeatedImmutablePayload::new(&nested);
            for _ in 0..2 {
                let mut bytes = Vec::new();
                serialize_to_writer(&source, &mut bytes).unwrap();
                assert_eq!(bytes, expected);
            }
        }
    }
    while held.pop().is_some() {}
}

#[test]
fn scratch_overflow_and_short_comparisons_keep_the_iterator_verdict() {
    let values = vec![42_u32; 410];
    let single = Single(&values);
    let (expected, _) = encode_bare_with_flags(&single).unwrap();
    let mut scratch = vec![0; expected.len()];
    for len in [0, 8, 9, expected.len() - 1, expected.len()] {
        let actual = Encoder::try_scratch(&values, &mut scratch[..len]).unwrap();
        assert_eq!(actual, (len == expected.len()).then_some((len, true)));
        let compare = |v: &dyn SerializePayload| {
            match_canonical_payload(v, &expected[..len], true).map_err(|e| format!("{e:?}"))
        };
        assert_eq!(compare(&values), compare(&single));
    }
    assert_eq!(scratch, expected);
}

#[test]
fn limits_charge_every_scalar_and_keep_the_first_refusal() {
    let values = vec![42_u64; 300];
    let single = Single(&values);
    for flags in LAYOUTS {
        let _layout = DecodeFlagsGuard::enter(flags);
        let exact = encoded_payload_len(&single).unwrap();
        for limit in [0, 1, exact / 2, exact - 1, exact] {
            let count = |v: &dyn SerializePayload| {
                encoded_payload_len_bounded(v, limit).map_err(|e| format!("{e:?}"))
            };
            assert_eq!(count(&values), count(&single));
        }
        for (bytes, operations, depth) in [
            (exact, 10000, 8),
            (10000, 15, 8),
            (10000, 10000, 0),
            (10000, 10000, 8),
        ] {
            let limits = EncodeWorkLimits {
                max_frame_bytes: usize::MAX,
                max_byte_visits: bytes,
                max_operations: operations,
                max_depth: depth,
            };
            let charged = |value: &dyn SerializePayload| {
                let mut budget = EncodeWorkBudget::new(10000, 10000);
                let mut out = Vec::new();
                let result = with_cumulative_encode_work(&mut budget, || {
                    with_bounded_encode_work(limits, || serialize_to_buffer(value, &mut out))
                })
                .unwrap();
                (
                    format!("{result:?}"),
                    out,
                    budget.remaining_byte_visits(),
                    budget.remaining_operations(),
                )
            };
            assert_eq!(charged(&values), charged(&single));
        }
    }
}

#[test]
fn a_short_writer_fails_before_a_later_length_overrun() {
    let values = vec![0x0102_0304_u32; 64];
    for flags in LAYOUTS {
        let _layout = DecodeFlagsGuard::enter(flags);
        let exact = encoded_payload_len(&values).unwrap();
        for bound in [exact - 1, exact] {
            for capacity in [0, 1, 8, 9, 10, 33, exact - 2, exact] {
                let write = |value: &dyn SerializePayload| {
                    let _context = EncodeContextGuard::enter();
                    let mut bytes = vec![0; capacity];
                    let result = serialize_to_writer_exact(value, &mut bytes.as_mut_slice(), bound);
                    (format!("{result:?}"), bytes, compact_len_used())
                };
                assert_eq!(
                    write(&values),
                    write(&Single(&values)),
                    "{flags:#x}, {bound}, {capacity}"
                );
            }
        }
    }
}
