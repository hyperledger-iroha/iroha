//! Batched records and scalars carry the bytes, errors and charges of individual fields.

use super::*;

#[derive(Clone, crate::SerializePayload)]
struct Record<const N: usize>([u8; N]);

#[derive(Clone, crate::SerializePayload)]
struct Named {
    #[norito(skip)]
    _local: u32,
    digest: [u8; 32],
}

/// The reference: every record is framed on its own.
struct Single<'a, T>(&'a [T]);

impl<T: SerializePayload> SerializePayload for Single<'_, T> {
    fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
        write_entry_count(writer, self.0.len())?;
        for item in self.0 {
            write_len_prefixed(writer, item)?;
        }
        Ok(())
    }
}

/// A sequence inside an enclosing field, where lengths and limits are in force.
struct Nested<'a>(&'a dyn SerializePayload);

impl SerializePayload for Nested<'_> {
    fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
        write_len_prefixed(writer, &7_u16)?;
        write_len_prefixed(writer, self.0)?;
        write_len_prefixed(writer, &"tail".to_owned())
    }
}

const LAYOUTS: [u8; 3] = [0, header_flags::COMPACT_LEN, DENSE_LAYOUT_CODE];

fn records<const N: usize>(count: usize) -> Vec<Record<N>> {
    (0..count)
        .map(|index| Record(core::array::from_fn(|at| (index * 31 + at) as u8)))
        .collect()
}

fn buffered(value: &dyn SerializePayload) -> Vec<u8> {
    let mut bytes = Vec::new();
    serialize_to_buffer(value, &mut bytes).unwrap();
    bytes
}

fn assert_same_encoding<T: SerializePayload + Clone>(items: &[T]) {
    for flags in LAYOUTS {
        let _flags = DecodeFlagsGuard::enter(flags);
        let (list, single) = (items.to_vec(), Single(items));
        let pairs: [(&dyn SerializePayload, &dyn SerializePayload); 2] =
            [(&list, &single), (&Nested(&list), &Nested(&single))];
        for (blocks, reference) in pairs {
            let expected = buffered(reference);
            assert_eq!(
                buffered(blocks),
                expected,
                "{} items, {flags:#x}",
                items.len()
            );
            assert_eq!(encoded_payload_len(blocks).unwrap(), expected.len());
            let mut streamed = Vec::new();
            serialize_to_writer(blocks, &mut streamed).unwrap();
            assert_eq!(streamed, expected, "streamed, {flags:#x}");
            // An immutable source replays the child lengths its first pass recorded.
            let mut replayed = Vec::new();
            let source = RepeatedImmutablePayload::new(blocks);
            for _ in 0..2 {
                replayed.clear();
                serialize_to_writer(&source, &mut replayed).unwrap();
                assert_eq!(replayed, expected, "replayed, {flags:#x}");
            }
            let (result, exact) = compare_payload(blocks, &expected);
            exact.finish_exact(result).unwrap();
        }
    }
}

#[test]
fn blocks_have_the_bytes_of_single_records_at_every_destination() {
    // 60 records of 32 bytes fill one block.
    for count in [0, 1, 2, 59, 60, 61, 120, 121, 500] {
        assert_same_encoding(&records::<32>(count));
    }
    // One-byte lengths end at 126 bytes; longer records keep their own frames.
    for count in [0, 1, 40] {
        assert_same_encoding(&records::<0>(count));
        assert_same_encoding(&records::<1>(count));
        assert_same_encoding(&records::<126>(count));
        assert_same_encoding(&records::<127>(count));
        assert_same_encoding(&records::<300>(count));
        assert_same_encoding(&vec![
            Named {
                _local: 9,
                digest: [5; 32]
            };
            count
        ]);
    }
}

#[test]
fn scalar_blocks_preserve_wire_values_and_child_length_replay() {
    // After the count, a block holds 127 fixed, 305 compact or 306 dense u32 fields.
    for n in [0, 1, 2, 3, 4, 126, 127, 128, 304, 305, 306, 307, 615] {
        assert_same_encoding(&(0..n).map(|i| u32::MAX - i).collect::<Vec<_>>());
    }
    assert_same_encoding(&[true, false, false, true]);
    assert_same_encoding(&[-1_i8, 0, 1, i8::MIN]);
    assert_same_encoding(&[u16::MAX, 1, 2, 3]);
    assert_same_encoding(&[0_usize, 1, usize::MAX, 7]);
    assert_same_encoding(&[isize::MIN, isize::MAX, -1, 0]);
    assert_same_encoding(&[0_u128, u128::MAX, 1, 2].repeat(40));
    assert_same_encoding(&['a', '\0', '🦀', char::MAX]);
    assert_same_encoding(&[NonZeroU64::MAX; 4]);
    assert_same_encoding(&[0.0, -0.0, f32::from_bits(0xffc0_1234), f32::INFINITY]);
}

#[test]
fn scalar_arrays_omit_the_count_and_borrowed_slices_include_it() {
    let values = [0x092a_u16, 0x00ff, 0x0100, 0xffff];
    for flags in LAYOUTS {
        let _flags = DecodeFlagsGuard::enter(flags);
        let mut body = Vec::new();
        for item in values {
            if flags == 0 {
                body.extend_from_slice(&2_u64.to_le_bytes());
            } else {
                body.push(2);
            }
            body.extend_from_slice(&item.to_le_bytes());
        }
        assert_eq!(buffered(&values), body);
        assert_eq!(
            <[u16; 4]>::decode_from_slice(&body).unwrap(),
            (values, body.len())
        );
        let mut wire = Vec::new();
        write_element_slice(&mut Encoder::for_buffer(&mut wire), &values).unwrap();
        let mut expected = if flags == DENSE_LAYOUT_CODE {
            vec![4]
        } else {
            4_u64.to_le_bytes().to_vec()
        };
        expected.extend(body);
        assert_eq!(wire, expected);
        assert_eq!(
            Vec::<u16>::decode_from_slice(&wire).unwrap(),
            (values.to_vec(), wire.len())
        );
    }
}

#[test]
fn a_record_is_two_length_bytes_and_its_field() {
    let mut expected = 2_u64.to_le_bytes().to_vec();
    for byte in [1, 2] {
        expected.extend([33, 32]);
        expected.extend([byte; 32]);
    }
    assert_eq!(
        buffered(&vec![Record([1_u8; 32]), Record([2; 32])]),
        expected
    );
}

struct CountingWrites(usize);

impl Write for CountingWrites {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0 += 1;
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
fn scalar_blocks_propagate_a_partial_writer_failure() {
    let values = vec![0xabcd_1234_u32; 615];
    for flags in LAYOUTS {
        let _flags = DecodeFlagsGuard::enter(flags);
        let expected = buffered(&Single(&values));
        let mut writes = CountingWrites(0);
        serialize_to_writer(&values, &mut writes).unwrap();
        assert!(writes.0 < 10, "expected block writes, got {}", writes.0);
        for limit in [0, 1, 32, 1536, expected.len() - 1] {
            let mut output = vec![0; limit];
            let error = serialize_to_writer(&values, &mut output.as_mut_slice()).unwrap_err();
            assert!(matches!(error, Error::Io(err) if err.kind() == std::io::ErrorKind::WriteZero));
            assert_eq!(output, expected[..limit]);
        }
    }
}

#[test]
fn records_leave_in_blocks_only_where_lengths_are_compact() {
    let list = records::<32>(121);
    for (flags, blocks) in [(0, false), (LAYOUTS[1], true), (LAYOUTS[2], true)] {
        let _flags = DecodeFlagsGuard::enter(flags);
        let mut writes = CountingWrites(0);
        serialize_to_writer(&list, &mut writes).unwrap();
        // The count and three blocks, or at least a prefix and a payload per record.
        assert_eq!(writes.0 == 4, blocks, "{} writes, {flags:#x}", writes.0);
        assert!(blocks || writes.0 > 2 * list.len());
    }
}

#[test]
fn comparisons_reach_the_verdict_of_single_records() {
    let list = records::<32>(3);
    let verdict = |value: &dyn SerializePayload, expected: &[u8]| {
        let (result, exact) = compare_payload(value, expected);
        let matched = exact.matched_len();
        match (exact.mismatched(), exact.is_complete()) {
            (true, _) => None,
            (false, complete) => Some((format!("{result:?}"), complete, matched)),
        }
    };
    for flags in LAYOUTS {
        let _flags = DecodeFlagsGuard::enter(flags);
        let (nested, single) = (Nested(&list), Single(&list));
        let reference = Nested(&single);
        let encoding = buffered(&reference);
        for index in 0..encoding.len() {
            let mut variants = vec![encoding[..index].to_vec()];
            for change in [0x01, 0x80, 0xff] {
                variants.push(encoding.clone());
                variants.last_mut().unwrap()[index] ^= change;
            }
            variants.push(encoding.clone());
            variants.last_mut().unwrap().insert(index, 1);
            for expected in variants {
                assert_eq!(
                    verdict(&nested, &expected),
                    verdict(&reference, &expected),
                    "{flags:#x}, {expected:02x?}"
                );
            }
        }
        assert_eq!(
            verdict(&nested, &encoding),
            Some(("Ok(())".to_owned(), true, encoding.len()))
        );
    }
}

#[test]
fn the_nesting_ceiling_refuses_records_as_before() {
    let list = records::<32>(70);
    let mut held = Vec::new();
    for depth in 0..=MAX_VALUE_NESTING_DEPTH {
        for items in [&list[..], &[]] {
            let encode = |value: &dyn SerializePayload| {
                format!("{:?}", serialize_to_buffer(value, &mut Vec::new()))
            };
            let blocks = encode(&items.to_vec());
            assert_eq!(blocks, encode(&Single(items)), "depth {depth}");
            assert_eq!(
                blocks == "Ok(())",
                depth < MAX_VALUE_NESTING_DEPTH || items.is_empty()
            );
        }
        if depth < MAX_VALUE_NESTING_DEPTH {
            held.push(EncodeValueDepthGuard::enter().unwrap());
        }
    }
    // Comparison must reject a missing record prefix before trying to enter the record.
    let count_only = (list.len() as u64).to_le_bytes();
    for value in [&list as &dyn SerializePayload, &Single(&list)] {
        assert!(matches!(
            match_canonical_payload(value, &count_only, true),
            Err(Error::LengthMismatch)
        ));
    }
    while held.pop().is_some() {}
}

#[test]
fn bounded_scopes_charge_every_record() {
    assert_charges(records::<32>(121));
    for flags in LAYOUTS {
        let _flags = DecodeFlagsGuard::enter(flags);
        assert_charges(vec![42_u32; 333]);
    }
}

fn assert_charges<T: SerializePayload>(list: Vec<T>) {
    let single = Single(&list);
    let limits = EncodeWorkLimits {
        max_frame_bytes: usize::MAX,
        max_byte_visits: usize::MAX,
        max_operations: usize::MAX,
        max_depth: MAX_VALUE_NESTING_DEPTH,
    };
    let charge = |value: &dyn SerializePayload| {
        let mut budget = EncodeWorkBudget::new(1 << 30, 1 << 30);
        let bytes = with_cumulative_encode_work(&mut budget, || {
            with_bounded_encode_work(limits, || {
                let mut bytes = Vec::new();
                serialize_to_buffer(value, &mut bytes)?;
                Ok(bytes)
            })
        })
        .unwrap()
        .unwrap();
        (
            bytes,
            budget.remaining_byte_visits(),
            budget.remaining_operations(),
        )
    };
    assert_eq!(charge(&list), charge(&single));
    assert!(charge(&list).2 < (1 << 30) - 2 * list.len());
    let refusal = |value: &dyn SerializePayload, limit| {
        encoded_payload_len_bounded(value, limit).map_err(|error| format!("{error:?}"))
    };
    let exact = encoded_payload_len(&list).unwrap();
    for limit in [0, 1, exact / 2, exact - 1, exact, exact * 2] {
        assert_eq!(refusal(&list, limit), refusal(&single, limit), "{limit}");
    }
}

/// Reports `reported` items whatever it yields.
struct Reports<I> {
    items: I,
    reported: usize,
}

impl<I: Iterator> Iterator for Reports<I> {
    type Item = I::Item;
    fn next(&mut self) -> Option<I::Item> {
        self.items.next()
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.reported, Some(self.reported))
    }
}

impl<I: Iterator> ExactSizeIterator for Reports<I> {}

#[test]
fn a_wrong_item_count_is_refused() {
    let list = records::<32>(121);
    for flags in LAYOUTS {
        let _flags = DecodeFlagsGuard::enter(flags);
        for (actual, reported) in [(0, 1), (1, 0), (61, 60), (60, 61), (121, 121)] {
            let items = Reports {
                items: list[..actual].iter(),
                reported,
            };
            let result = write_element_sequence::<Record<32>, _>(
                &mut Encoder::for_buffer(&mut Vec::new()),
                items,
            );
            if actual == reported {
                result.unwrap();
            } else {
                assert!(matches!(result, Err(Error::LengthMismatch)));
            }
        }
    }
}
