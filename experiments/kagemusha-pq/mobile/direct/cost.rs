//! Builder rows for one parent's direct polynomial transcript and evaluations.
//! Excludes query derivation, authentication, other proof checks and finalization.

#[cfg(test)]
#[test]
fn direct_recursion_gate_cost() {
    use crate::{
        B, F,
        suite::{H, config},
    };
    use plonky2::{iop::challenger::RecursiveChallenger, util::reducing::ReducingFactorTarget};

    const COEFFICIENTS: usize = 8_192;
    const LIMIT: usize = 16_384;

    let mut builder = B::new(config());
    let coefficients = builder.add_virtual_extension_targets(COEFFICIENTS);
    let mut challenger = RecursiveChallenger::<F, H, 2>::new(&mut builder);
    let start = builder.num_gates();
    challenger.observe_extension_elements(&coefficients);
    // Observing only buffers the coefficients. Squeeze to emit the permutations.
    let _challenge = challenger.get_challenge(&mut builder);
    let absorbed = builder.num_gates() - start;
    // The wallet sponge takes eight base words per three-row permutation.
    assert_eq!(absorbed, (2 * COEFFICIENTS).div_ceil(8) * 3);

    let mut positions = 0;
    while builder.num_gates() - start <= LIMIT {
        let before = builder.num_gates();
        // Each query has a fresh base-field point and a separate claimed value.
        // All queries share the coefficients already absorbed above.
        let point = builder.add_virtual_target();
        let x = builder.convert_to_ext(point);
        let value = ReducingFactorTarget::new(x).reduce(&coefficients, &mut builder);
        let claimed = builder.add_virtual_extension_target();
        builder.connect_extension(value, claimed);

        positions += 1;
        let delta = builder.num_gates() - before;
        let total = builder.num_gates() - start;
        // With 53 wires and 40 routed wires, one reduction row holds 12
        // quadratic-extension coefficients, including zero padding at the end.
        assert_eq!(delta, COEFFICIENTS.div_ceil(12));
        println!(
            "direct coefficients={COEFFICIENTS} positions={positions} absorb_rows={absorbed} \
             point_rows={delta} horner_rows={} total_rows={total} limit={LIMIT}",
            total - absorbed
        );
    }
    assert_eq!(positions, 15);
}
