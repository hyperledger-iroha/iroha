/// Run the written blocks once and scatter their two committed states
/// directly into the compact WHIR stack. Whole blocks past the physical
/// prefix share the witness for a single zero-input block.
pub(crate) fn generate(
    shape: Shape,
    inputs: &[[u64; STATE_LANES]],
    layout: &fastpq_xmss_kernel::StackLayout,
) -> (Witness, Vec<F64>) {
    const SLOTS: usize = 2 * STATE_LANES;
    let sizes = [layout.domain_size(0), layout.domain_size(1)];
    let capacity = sizes[0] + sizes[1];
    assert_eq!(shape.slots(), SLOTS);
    assert_eq!(shape.n(), capacity.next_power_of_two());
    assert!(inputs.len() <= capacity);

    let written = inputs.len().div_ceil(BLOCK);
    let mut extent = Extent::new(0, written);
    let slots: Vec<_> = (0..written).map(|g| extent.slot(g)).collect();
    let pad = padding(shape, written);
    let mut stack = vec![F64(0); layout.words()];
    let mut first = 0;
    for (index, size) in sizes.into_iter().enumerate() {
        if size == 0 {
            break;
        }
        // Each window writes only its live slots. The head and tail may
        // occupy one another's spare slots, even in reverse slot order.
        let ranges = std::array::from_fn(|slot| {
            let start = layout.slot_start(index, slot);
            start..start + size
        });
        let columns = stack
            .get_disjoint_mut(ranges)
            .expect("disjoint Keccak slots");
        parallel::map_reduce_chunks_mut(
            columns,
            [BLOCK; SLOTS],
            || (),
            || (),
            |(), (), local, mut lanes| {
                let g = first + local;
                if g < written {
                    let batch = &inputs[g * BLOCK..((g + 1) * BLOCK).min(inputs.len())];
                    // SAFETY: Each domain covers a disjoint range of whole
                    // blocks. Task g alone writes its slot of the live extent.
                    unsafe {
                        block(shape.depth(), batch, Some(slots[g]), |slot, w, words| {
                            let dst = lanes.get_mut(slot).expect("committed slot");
                            dst[w * 64..][..64].copy_from_slice(&words.map(F64));
                        });
                    }
                } else {
                    // These steps are padding inside a committed window.
                    // Inputs are already zero. Repeat each midpoint lane
                    // from the same all-zero witness used by the reduction.
                    let (_, words) = pad.as_ref().expect("zero-input block");
                    for (slot, dst) in lanes.into_iter().enumerate().skip(STATE_LANES) {
                        dst.fill(F64(words[slot * BLOCK]));
                    }
                }
            },
            |(), ()| (),
        );
        first += size / BLOCK;
    }
    // SAFETY: The two dispatches have joined. They wrote every extent
    // block below written, and padding() initialized its own single block.
    let witness = unsafe {
        Witness::from_extents(shape, vec![extent], written, pad.map(|(extent, _)| extent))
    };
    (witness, stack)
}

#[cfg(test)]
mod compact_tests {
    use super::*;
    use fastpq_xmss_kernel::StackLayout;

    #[test]
    fn partial_blocks_and_complete_padding_use_the_same_zero_input_state() {
        let midpoint = StackLayout::padding_state();
        for logs in [&[10][..], &[11, 10], &[12, 10], &[13, 10]] {
            let layout = StackLayout::new(logs).unwrap();
            let head = layout.domain_size(0);
            let last = logs.len() - 1;
            let count = if last == 0 { 1 } else { head + 1 };
            let mut inputs = vec![[0; STATE_LANES]; count];
            inputs[count - 1][0] = 17;
            let (witness, stack) = generate(Shape::new(count.max(head), 12), &inputs, &layout);
            assert_eq!(stack.len(), layout.words());
            assert_eq!(witness.written(), count.div_ceil(BLOCK));
            assert_eq!(stack[layout.slot_start(last, 0)], F64(17));
            for (lane, value) in midpoint.into_iter().enumerate() {
                let start = layout.slot_start(last, STATE_LANES + lane);
                assert!(
                    stack[start + 1..start + 1024]
                        .iter()
                        .all(|&x| x == F64(value))
                );
            }
            let empty = witness.written();
            for round in 0..=ROUNDS {
                assert_eq!(
                    witness.layer(round, empty),
                    witness.layer(round, witness.shape.n_blocks() - 1)
                );
            }
        }
    }
}
