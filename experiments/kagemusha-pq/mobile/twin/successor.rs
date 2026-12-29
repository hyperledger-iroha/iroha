//! Test-only second application of the monetary reduction to the linked
//! Receive circuit. The original parent keys identify its inputs. The
//! distinct key of this diagnostic is never a monetary verification key.
//! TODO: authenticate both private reads and prove a common active key
//! across every role and step before any alternative wallet verification.
use super::*;

const SOURCE: usize = 983_704;
const TRACE: usize = 2 * (P + 8 + 2 * (MASKS + 1 + 39 + 2 + 20 + 1) + 8 + 2 * 24 * 2);

fn compare(
    trace: &[Target],
    expected: &[F],
    mut read: impl FnMut(Target) -> Option<F>,
) -> Result<()> {
    ensure!(
        trace.len() == TRACE && expected.len() == TRACE,
        "private register count"
    );
    for (&t, &v) in trace.iter().zip(expected) {
        ensure!(read(t) == Some(v), "private intermediate mismatch");
    }
    Ok(())
}
pub(super) fn prove(
    mut b: B,
    pw: PartialWitness<F>,
    trace: &[Target],
    expected: &[F],
) -> Result<()> {
    ensure!(b.num_public_inputs() == P && expected.len() == P + TRACE);
    let zero = b.zero();
    let gates = b.num_gates();
    let mut g = Plan::routed(&b)?;
    let private = g.private.len();
    ensure!(
        private <= SOURCE - 2 * MASKS,
        "linked source exceeds fixed capacity"
    );
    // Preserve the fixed mask offsets. Padding positions are the constant
    // zero target, cannot occur as any original route, and have zero weight.
    g.private.resize(SOURCE - 2 * MASKS, zero);
    let unused = SOURCE - 2 * MASKS - private;
    let data = b.build::<Config>();
    let rows = data.common.degree();
    ensure!(rows == N && data.common.num_public_inputs == P);
    let witness =
        generate_partial_witness::<F, Config, 2>(pw.clone(), &data.prover_only, &data.common)?;
    compare(trace, &expected[P..], |t| witness.try_get_target(t))?;
    ensure!(witness.get_target(zero) == F::ZERO);
    drop(witness);
    let mut reduced = None;
    let public = g.audit(&data, &pw, &mut reduced)?;
    ensure!(public == expected[..P]);
    let proof = data.prove(pw)?;
    ensure!(proof.public_inputs == public);
    let bytes = proof.to_bytes().len();
    data.verify(proof)?;
    drop(data);
    eprintln!(
        "successor_checked=true private_registers={TRACE} public={P} gates={gates} rows={rows} kinds={} private={private} fixed_zero_padding={unused} proof_bytes={bytes} opening_pending=true",
        g.kinds.len()
    );
    let c = reduced.ok_or_else(|| anyhow::anyhow!("missing next reduction"))?;
    ensure!(c.public == public);
    let q = g.query(&public, &c.tape)?;
    ensure!(
        q.target == c.target
            && q.weights[private..private + unused]
                .iter()
                .all(|&x| x == E::ZERO)
    );
    let v = point::reduce(&public, &c.tape, &q, &c.messages)?;
    let program = project::next(&g, &c)?;
    // Synthesize one further verifier slot against this new routing map.
    // Count the actual Plonky2 gates before any blinding or finalization.
    let mut next = crate::recursive::builder(2);
    let mut witness = PartialWitness::new();
    let (vars, out, r, beta, gamma) = slot(&mut next, &g);
    let (point, value) = terminal(&mut next, &vars, out);
    let before = next.num_gates();
    let roots = program.render(&mut next, &r, &beta, &gamma, &point);
    let projected = guarded_weights(&mut next, &roots, &point);
    for (x, w) in projected.into_iter().zip(vars.weights) {
        next.connect_extension(x, w);
    }
    vars.assign(&mut witness, &c, &v)?;
    let mut checks = Vec::new();
    let mut wires = Vec::new();
    c.gap.boundary.constrain(
        &mut next,
        &mut witness,
        &mut checks,
        &mut wires,
        &vars.public,
        &vars.digest,
        &point,
        value,
    )?;
    let size = next.num_gates();
    eprintln!(
        "successor_slot before_projection={before} single_slot_gates={size} exceeds_domain={} authentication_pending=true",
        size >= N
    );
    // Retain gate definitions and pre-build constants for direct replay.
    // No generated proof object or public inputs are used to stand in for
    // the next verifier. Finalization here creates the copy forest and
    // witness generators without committing to any public columns.
    let rows: Vec<_> = next
        .formal_export_view()
        .gate_instances
        .iter()
        .map(|inst| (inst.gate_ref.clone(), inst.constants.clone()))
        .collect();
    ensure!(rows.len() == size && wires.len() == checks.len() && checks.len() == 104);
    let layout = next.build_with_options::<Config>(false);
    let assigned =
        generate_partial_witness::<F, Config, 2>(witness, &layout.prover_only, &layout.common)?;
    for (&t, &x) in wires.iter().zip(&checks) {
        ensure!(assigned.try_get_target(t) == Some(x), "next tensor wire");
    }
    for (t, x) in point
        .into_iter()
        .zip(v.point)
        .chain([(out, c.target), (value, v.value)])
        .chain(projected.into_iter().zip(v.weights))
    {
        ensure!(
            assigned.get_extension_target(t) == x,
            "next reduction output"
        );
    }
    let mut constraints = 0usize;
    for (i, (gate, constant)) in rows.iter().enumerate() {
        let mut cell = Cell::EMPTY;
        ensure!(
            gate.0.num_wires() <= W
                && gate.0.num_constants() <= 2
                && gate.0.num_constants() <= constant.len()
        );
        for (k, x) in constant.iter().take(gate.0.num_constants()).enumerate() {
            cell.c[k] = E::from(*x);
        }
        for j in 0..gate.0.num_wires() {
            cell.w[j] = E::from(
                assigned
                    .try_get_target(Target::wire(i, j))
                    .unwrap_or(F::ZERO),
            );
        }
        // The generator originally reserved these positions, which can
        // receive different builder constants at finalization.
        for (k, j) in gate.0.extra_constant_wires() {
            cell.w[j] = cell.c[k];
        }
        let residual = cell.eval(gate);
        ensure!(
            residual.len() == gate.0.num_constraints() && residual.iter().all(|&x| x == E::ZERO),
            "next row {i} {}",
            gate.0.id()
        );
        constraints += residual.len();
    }
    eprintln!(
        "successor_assigned rows={} prebuild_gates={size} constraints={constraints} boundary_words={} public_opening=false",
        layout.common.degree(),
        checks.len()
    );
    Ok(())
}
#[test]
fn private_trace_rejects_missing_or_changed_register() -> Result<()> {
    let ids = vec![Target::wire(0, 0); TRACE];
    let mut values = vec![F::ONE; TRACE];
    compare(&ids, &values, |_| Some(F::ONE))?;
    ensure!(compare(&ids, &values, |_| None).is_err());
    values[TRACE - 1] = F::ZERO;
    ensure!(compare(&ids, &values, |_| Some(F::ONE)).is_err());
    ensure!(compare(&ids[..TRACE - 1], &values, |_| Some(F::ONE)).is_err());
    Ok(())
}
