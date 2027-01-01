//! Fixed shape for two conditional parent reductions and a joint routing check.
//! Only the public table is accumulated. The private tensor reads are
//! compared to the native witness in this test, pending an opening proof.
use super::*;
use plonky2::iop::target::BoolTarget;

// Both transmitted draws and inherited draws respect the sampler domain.
fn distinct(b: &mut B, left: &[X], right: &[X], active: BoolTarget) {
    let mut same = active;
    for (x, y) in left.iter().zip(right) {
        for (&a, &z) in x.0.iter().zip(&y.0) {
            let equal = b.is_equal(a, z);
            same = b.and(same, equal);
        }
    }
    b.assert_zero(same.target);
}

fn route_domain(b: &mut B, rows: &[[X; 7]; 2], active: BoolTarget) {
    let one = b.one_extension();
    let mut guard = one;
    for r in rows {
        for &x in &r[..6] {
            let delta = b.sub_extension(x, one);
            let term = b.mul_extension(delta, x);
            guard = b.mul_extension(guard, term);
        }
    }
    let off = b.not(active);
    let off = b.convert_to_ext(off.target);
    let denom = b.add_extension(off, guard);
    let inv = b.inverse_extension(denom);
    let check = b.mul_extension(inv, denom);
    b.connect_extension(check, one);
    distinct(b, &rows[0][..6], &rows[1][..6], active);
}

struct Slot {
    active: BoolTarget,
    vars: Input,
    incoming: [[X; 7]; 2],
    roots: [X; 38],
    fixed: [X; K + 3],
    r: [X; R],
    beta: [X; R],
    gamma: [X; W],
    point: [X; 20],
    value: X,
    source: source::Source,
    boundary: Vec<Target>,
    translated: gap::orbit::Rows,
}
impl Slot {
    fn build(
        b: &mut B,
        occupied: usize,
        kinds: &[GateRef<F, 2>],
        active: BoolTarget,
        public: [Target; P],
    ) -> Self {
        let vars = Input::allocate(b);
        for (a, p) in vars.public.into_iter().zip(public) {
            b.connect(a, p);
        }
        let incoming = from_fn(|_| from_fn(|_| b.add_virtual_extension_target()));
        let zero = b.zero_extension();
        for x in incoming.into_iter().flatten() {
            let allowed = b.scalar_mul_ext(active.target, x);
            b.connect_extension(allowed, x);
        }
        let (t, y, r, beta, gamma) = preamble(b, &vars, Some(&incoming));
        let fixed = from_fn(|_| b.add_virtual_extension_target());
        let out = residual(
            b,
            &vars,
            kinds,
            t,
            from_fn(|i| fixed[i]),
            [fixed[K], fixed[K + 1]],
        );
        let difference = b.sub_extension(y, out);
        let mut claim = b.sub_extension(difference, fixed[K + 2]);
        for (&g, &w) in gamma.iter().zip(&vars.wires) {
            claim = b.mul_add_extension(g, w, claim);
        }
        let (point, value) = terminal(b, &vars, claim);
        let roots = from_fn(|_| b.add_virtual_extension_target());
        let projections = guarded_weights(b, Some(active), &roots, &point);
        for (x, w) in projections.into_iter().zip(vars.weights) {
            b.connect_extension(x, w);
        }
        let mut public = vars.public.to_vec();
        public.extend(incoming.into_iter().flatten().flat_map(|x| x.0));
        let source = source::Source::build(b, active, vars.digest);
        source.bind_context(b, active, &public);
        let (boundary, residues) = gap::narrow::layout(
            b,
            &public,
            &vars.digest,
            &point,
            value,
            &source.pads,
            &source.coins,
            from_fn(|i| {
                let (j, k, l) = gap::narrow::seed_position(i);
                vars.rounds[j][k].0[l]
            }),
            active,
            occupied,
        );
        route_domain(b, &incoming, active);
        // Unused ports contain the neutral assignment. There is no
        // inactive inherited opening, even on the first Boot.
        let inactive = b.not(active);
        for x in vars
            .rounds
            .iter()
            .flatten()
            .chain(&vars.wires)
            .chain(&vars.messages)
            .chain(residues.iter().flatten())
            .chain(&roots)
            .chain(&fixed)
        {
            let disabled = b.scalar_mul_ext(inactive.target, *x);
            b.connect_extension(disabled, zero);
        }
        for &x in vars
            .digest
            .iter()
            .chain(&boundary[..8])
            .chain(&vars.public[..WIDTH])
        {
            let disabled = b.mul(inactive.target, x);
            b.assert_zero(disabled);
        }
        Self {
            active,
            vars,
            incoming,
            roots,
            fixed,
            r,
            beta,
            gamma,
            point,
            value,
            source,
            boundary,
            translated: residues,
        }
    }
    fn public(&self) -> Vec<Target> {
        self.vars
            .public
            .into_iter()
            .chain(self.incoming.into_iter().flatten().flat_map(|x| x.0))
            .collect()
    }
    fn observe(&self, fs: &mut RcFs) {
        fs.observe_elements(&self.public());
        fs.observe_element(self.active.target);
        fs.observe_elements(&self.vars.digest);
        for row in &self.vars.rounds {
            fs.observe_extension_elements(row);
        }
        fs.observe_extension_elements(&self.vars.wires);
        fs.observe_extension_elements(&self.vars.messages);
        // Match the native zero transcript on inactive slots. Absorb all
        // powers, stream scales, pad weights and the adjusted targets.
        fs.observe_elements(&self.boundary);
        fs.observe_extension_elements(&self.vars.weights);
        fs.observe_extension_elements(&self.roots);
        fs.observe_extension_elements(&self.fixed);
    }
    fn claim(&self, b: &mut B, m: &[X; 54]) -> Result<X> {
        let tail = address::tail(b, &self.r, &self.beta, &self.gamma, &self.point)?;
        let mut y = b.mul_extension(self.incoming[0][6], m[52]);
        y = b.mul_add_extension(self.incoming[1][6], m[53], y);
        for j in 0..38 {
            let root = b.sub_extension(self.roots[j], tail[j]);
            y = b.mul_add_extension(m[j], root, y);
        }
        y = b.mul_add_extension(m[38], self.fixed[K + 2], y);
        for j in 0..K + 2 {
            y = b.mul_add_extension(m[39 + j], self.fixed[j], y);
        }
        Ok(y)
    }
    fn assign(&self, pw: &mut PartialWitness<F>, s: &Read<'_>) -> Result<()> {
        pw.set_bool_target(self.active, s.capture.is_some())?;
        if let Some(c) = s.capture {
            let shifts = &c.gap.shifts;
            self.source
                .assign(pw, &shifts.inner, &shifts.pads, &shifts.coins)?;
            self.vars.assign(pw, c, &s.point)?;
            let regs = c.gap.registers();
            pw.set_target_arr(&self.boundary[..8], &regs[..8])?;
            pw.set_target_arr(
                &self.boundary[gap::narrow::START..],
                &regs[gap::narrow::START..],
            )?;
        } else {
            self.source
                .assign(pw, &[F::ZERO; 8], &[F::ZERO; 8], &[F::ZERO; 29])?;
            pw.set_target_arr(
                &self.boundary[gap::narrow::START..],
                &[F::ZERO; gap::narrow::REGISTERS - gap::narrow::START],
            )?;
            pw.set_target_arr(&self.vars.public, &s.prefix)?;
            pw.set_target_arr(&self.vars.digest, &[F::ZERO; 8])?;
            pw.set_target_arr(&self.boundary[..8], &[F::ZERO; 8])?;
            for &wire in self
                .vars
                .rounds
                .iter()
                .flatten()
                .chain(&self.vars.wires)
                .chain(&self.vars.messages)
            {
                pw.set_extension_target(wire, E::ZERO)?;
            }
            for w in self.vars.weights {
                pw.set_extension_target(w, E::ONE)?;
            }
        }
        for (&t, &x) in self
            .incoming
            .iter()
            .flatten()
            .zip(s.incoming.iter().flatten())
            .chain(self.roots.iter().zip(&s.roots))
            .chain(self.fixed.iter().zip(&s.fixed))
        {
            pw.set_extension_target(t, x)?;
        }
        Ok(())
    }
    fn compare(&self, s: &Read<'_>, w: &impl Witness<F>) -> Result<()> {
        if let Some(c) = s.capture {
            for (&t, &x) in self
                .r
                .iter()
                .zip(&s.r)
                .chain(self.beta.iter().zip(&s.beta))
                .chain(self.gamma.iter().zip(&s.gamma))
                .chain(self.point.iter().zip(&s.point.point))
                .chain([(&self.value, &s.point.value)])
            {
                ensure!(w.get_extension_target(t) == x, "parent projection mismatch");
            }
            for (t, x) in self
                .translated
                .iter()
                .flatten()
                .zip(c.gap.translated.0.iter().flatten())
            {
                ensure!(
                    w.get_extension_target(*t) == *x,
                    "shift reconstruction mismatch"
                );
            }
            let values = c.gap.registers();
            ensure!(
                self.boundary.len() == gap::narrow::REGISTERS
                    && values.len() == self.boundary.len()
            );
            for (&t, x) in self.boundary.iter().zip(values) {
                ensure!(
                    w.try_get_target(t) == Some(x),
                    "boundary coordinate mismatch"
                );
            }
        }
        Ok(())
    }
}

pub(super) struct Circuit {
    pub(super) plan: Plan,
    occupied: usize,
    pub(super) table: Routing,
    pub(super) data: Data,
    slots: [Slot; 2],
    inputs: Inputs,
    key: [Target; P - WIDTH],
    salt: [[Target; 8]; 2],
    messages: Vec<X>,
    output: [X; 2],
}
struct Shape {
    b: B,
    slots: [Slot; 2],
    inputs: Inputs,
    key: [Target; P - WIDTH],
    salt: [[Target; 8]; 2],
    messages: Vec<X>,
    output: [X; 2],
}
impl Shape {
    fn new(kinds: &[GateRef<F, 2>], occupied: usize) -> Result<Self> {
        let mut b = route_builder();
        let parents: [[Target; P]; 2] = from_fn(|_| b.add_virtual_target_arr());
        let inputs = Inputs::new(&mut b);
        let (own, peer) = inputs.constrain(&mut b, &parents[0], &parents[1]);
        let key = b.add_virtual_target_arr::<{ P - WIDTH }>();
        b.register_public_inputs(&key);
        for parent in &parents {
            for (&inner, outer) in parent[WIDTH..].iter().zip(key) {
                b.connect(inner, outer);
            }
        }
        let child = b.formal_export_view().public_inputs.to_vec();
        ensure!(child.len() == P);
        let before = b.num_gates();
        let slots = [
            Slot::build(&mut b, occupied, kinds, own, parents[0]),
            Slot::build(&mut b, occupied, kinds, peer, parents[1]),
        ];
        let after = b.num_gates();
        let salt = from_fn(|_| b.add_virtual_target_arr());
        let mut outputs = [b.zero_extension(); 2];
        let mut draws = [[b.zero_extension(); 6]; 2];
        let mut all_messages = Vec::with_capacity(2 * MSG);
        let mut common = RcFs::new(&mut b);
        for &x in TAG {
            common.observe_element(b.constant(F::from_canonical_u8(x)));
        }
        common.observe_elements(&child);
        for slot in &slots {
            slot.observe(&mut common);
        }
        let state = common.compact(&mut b);
        for index in 0..2 {
            let batch_start = b.num_gates();
            let mut fs = RcFs::from_state(state);
            fs.observe_element(b.constant(F::from_canonical_usize(index)));
            fs.observe_elements(&salt[index]);
            let one = b.one_extension();
            let mut guard = one;
            let mut y = b.zero_extension();
            let mut mix = [[one; 54]; 2];
            for (slot, m) in slots.iter().zip(&mut mix) {
                for (j, v) in m.iter_mut().enumerate() {
                    let a = draw(&mut b, &mut fs, &mut guard);
                    *v = if j >= 52 {
                        a
                    } else {
                        b.scalar_mul_ext(slot.active.target, a)
                    };
                }
                let term = slot.claim(&mut b, m)?;
                y = b.add_extension(y, term);
            }
            let rounds = b.num_gates();
            let mut messages = Vec::with_capacity(MSG);
            let t = from_fn(|i| {
                let n = SIZES[i] - 1;
                let msg: Vec<_> = (0..2 * n)
                    .map(|_| b.add_virtual_extension_target())
                    .collect();
                fs.observe_extension_elements(&msg);
                let x = draw(&mut b, &mut fs, &mut guard);
                // The center coefficient belongs to the polynomial only.
                // Hash the two strict halves before reconstructing it.
                let mut coeffs = msg.clone();
                coeffs.insert(n, y);
                y = plonky2::util::reducing::ReducingFactorTarget::new(x).reduce(&coeffs, &mut b);
                messages.extend(msg);
                x
            });
            draws[index] = t;
            let finish = b.num_gates();
            let mut a = b.zero_extension();
            for (s, m) in slots.iter().zip(&mix) {
                let v = contract::coefficient(
                    &mut b,
                    &s.r,
                    &s.gamma,
                    &s.point,
                    &s.incoming,
                    &s.public(),
                    m,
                    t,
                );
                a = b.add_extension(a, v);
            }
            guard = b.mul_extension(a, guard);
            let inv = b.inverse_extension(guard);
            let check = b.mul_extension(inv, guard);
            b.connect_extension(check, one);
            let output = b.add_virtual_extension_target();
            let rhs = b.mul_extension(a, output);
            b.connect_extension(y, rhs);
            for x in t.into_iter().chain([output]) {
                b.register_public_inputs(&x.0);
            }
            ensure!(messages.len() == MSG && b.num_public_inputs() == P + 14 * (index + 1));
            outputs[index] = output;
            all_messages.extend(messages);
            eprintln!(
                "route_shape batch={index} inputs={before} slots={} mix={} rounds={} terminal={} total={} private_coefficients={MSG}",
                after - before,
                rounds - batch_start,
                finish - rounds,
                b.num_gates() - finish,
                b.num_gates()
            );
        }
        let yes = b.constant_bool(true);
        distinct(&mut b, &draws[0], &draws[1], yes);
        let messages = all_messages;
        let output = outputs;
        Ok(Self {
            b,
            slots,
            inputs,
            key,
            salt,
            messages,
            output,
        })
    }
}

// Start with no parent gate families and use each pass only to
// discover the next set. No partial layout can prove a step.
fn stable() -> Result<(Shape, Plan, usize)> {
    let mut kinds = Vec::new();
    let mut previous: Option<(Plan, usize)> = None;
    for pass in 1..=6 {
        // Only a stable plan can supply the cutoff. The first value
        // is a shape-discovery seed and never enters an accepted proof.
        let occupied = previous.as_ref().map_or(7 * SIZE / 16, |(_, n)| *n);
        let mut shape = Shape::new(&kinds, occupied)?;
        let zero = shape.b.zero();
        let mut plan = Plan::routed(&shape.b)?;
        let private = plan.private.len();
        // Duplicate existing constraints within a family, retaining
        // their constants and exact copy classes. The inactive suffix
        // has zero selectors and includes the final masked vertex.
        let mut aligned = Vec::new();
        for group in plan.rows.chunk_by(|a, b| a.k == b.k) {
            aligned.extend_from_slice(group);
            aligned.resize(aligned.len().next_multiple_of(256), group[0]);
        }
        ensure!(aligned.len() < N);
        plan.rows = aligned;
        ensure!(
            private <= PRIVATE && point::support::fits(private) && plan.aliases.is_empty(),
            "route capacity or public alias"
        );
        plan.private.resize(PRIVATE, zero);
        let stable = previous.as_ref().is_some_and(|(p, count)| {
            *count == private
                && p.kinds == plan.kinds
                && p.rows == plan.rows
                && p.fixed == plan.fixed
                && p.aliases == plan.aliases
                && p.public == plan.public
                && p.private == plan.private
        });
        eprintln!(
            "route_pass={pass} kinds={} private={private} aliases={} stable={stable}",
            plan.kinds.len(),
            plan.aliases.len()
        );
        if stable {
            ensure!(plan.kinds == kinds && private == occupied);
            gap::narrow::verify_layout(private)?;
            return Ok((shape, plan, private));
        }
        kinds = plan.kinds.clone();
        previous = Some((plan, private));
    }
    anyhow::bail!("no stable public routing relation")
}

#[test]
fn reconstruct_public_graph() -> Result<()> {
    let (_, a, na) = stable()?;
    let (_, b, nb) = stable()?;
    ensure!(na == nb && point::support::fits(na));
    ensure!(
        a.kinds == b.kinds
            && a.rows == b.rows
            && a.fixed == b.fixed
            && a.public == b.public
            && a.private == b.private
    );
    let first = Routing::compile(&a)?;
    let second = Routing::compile(&b)?;
    ensure!(!first.0.is_empty() && first.0 == second.0);
    ensure!(first.read([E::ZERO; 6]) == E::ZERO);
    let total = first.0.iter().map(|e| E::from(e.value)).sum::<E>();
    ensure!(second.read([E::ONE; 6]) == total);
    Ok(())
}

impl Circuit {
    pub(super) fn build() -> Result<Self> {
        let (
            Shape {
                mut b,
                slots,
                inputs,
                key,
                salt,
                messages,
                output,
            },
            plan,
            occupied,
        ) = stable()?;
        let table = Routing::compile(&plan)?;
        ensure!(table.read([E::ZERO; 6]) == E::ZERO);
        let gates = b.num_gates();
        while b.num_gates() <= N / 2 {
            b.add_gate(plonky2::gates::noop::NoopGate, vec![]);
        }
        let data = b.build::<Config>();
        ensure!(data.common.degree() == N && data.common.num_public_inputs == P + 28);
        eprintln!(
            "route_fixed rows={N} gates={gates} aligned={} edges={} public={} authentication_pending=true",
            plan.rows.len(),
            table.0.len(),
            P + 28
        );
        Ok(Self {
            plan,
            occupied,
            table,
            data,
            slots,
            inputs,
            key,
            salt,
            messages,
            output,
        })
    }

    pub(super) fn restore(&self, expected: &[F], bytes: &[u8]) -> Result<Routed> {
        let d = gap::public_reader::restore(&self.plan, self.occupied, expected, bytes, |x| {
            self.table.read(x)
        })?;
        eprintln!(
            "parent_restored bytes={} supplied_private_words=0 source_opening=false",
            bytes.len()
        );
        Routed::new(&d.public, &d.tape, d.target, &d.messages, d.frame)
    }

    pub(super) fn run(
        &self,
        child: &[F],
        parents: [Option<&Routed>; 2],
        assign: impl Fn(&Inputs, &mut PartialWitness<F>, &[F], &[F]) -> Result<()>,
    ) -> Result<Vec<u8>> {
        let clock = Instant::now();
        ensure!(child.len() == P && (parents[1].is_none() || parents[0].is_some()));
        let [left, right] = parents;
        let slots = [
            Read::new(&self.plan, left, child)?,
            Read::new(&self.plan, right, child)?,
        ];
        let mut slots = slots;
        let mut batches = Vec::new();
        for index in 0..2 {
            let mut batch = self.table.prove(child, &slots, index)?;
            self.table.verify(child, &slots, &batch, index)?;
            if right.is_some() {
                ensure!(
                    slots[0].prefix != slots[1].prefix && slots[0].incoming != slots[1].incoming
                );
                ensure!(self.table.verify(child, &slots, &batch, 1 - index).is_err());
                for i in [0, 254, 508, 762, 1272, 1398, MSG - 1] {
                    batch.messages[i] += E::ONE;
                    ensure!(self.table.verify(child, &slots, &batch, index).is_err());
                    batch.messages[i] -= E::ONE;
                }
                for i in 0..7 {
                    batch.carry[i] += E::ONE;
                    ensure!(self.table.verify(child, &slots, &batch, index).is_err());
                    batch.carry[i] -= E::ONE;
                }
                for i in 0..2 {
                    slots[i].roots[37] += E::ONE;
                    ensure!(self.table.verify(child, &slots, &batch, index).is_err());
                    slots[i].roots[37] -= E::ONE;
                    for j in 0..2 {
                        slots[i].incoming[j][6] += E::ONE;
                        ensure!(self.table.verify(child, &slots, &batch, index).is_err());
                        slots[i].incoming[j][6] -= E::ONE;
                    }
                }
                self.table.verify(child, &slots, &batch, index)?;
                eprintln!("route_mutations batch={index} rejected=21");
            }
            batches.push(batch);
        }
        ensure!(batches[0].carry[..6] != batches[1].carry[..6]);
        self.finish(
            child,
            &slots,
            &batches,
            assign,
            clock,
            clock.elapsed().as_millis(),
        )
    }

    fn finish(
        &self,
        child: &[F],
        slots: &[Read<'_>; 2],
        batches: &[Batch],
        assign: impl Fn(&Inputs, &mut PartialWitness<F>, &[F], &[F]) -> Result<()>,
        clock: Instant,
        elapsed: u128,
    ) -> Result<Vec<u8>> {
        let mut pw = PartialWitness::new();
        assign(
            &self.inputs,
            &mut pw,
            &slots[0].prefix[..WIDTH],
            &slots[1].prefix[..WIDTH],
        )?;
        pw.set_target_arr(&self.key, &child[WIDTH..])?;
        ensure!(batches.len() == 2);
        for (i, batch) in batches.iter().enumerate() {
            pw.set_target_arr(&self.salt[i], &batch.salt)?;
            for (&wire, &x) in self.messages[i * MSG..(i + 1) * MSG]
                .iter()
                .zip(&batch.messages)
            {
                pw.set_extension_target(wire, x)?;
            }
            pw.set_extension_target(self.output[i], batch.carry[6])?;
        }
        for (slot, s) in self.slots.iter().zip(slots) {
            slot.assign(&mut pw, s)?;
        }
        let data = &self.data;
        let w =
            generate_partial_witness::<F, Config, 2>(pw.clone(), &data.prover_only, &data.common)?;
        for (slot, s) in self.slots.iter().zip(slots) {
            slot.compare(s, &w)?;
        }
        let p: Vec<_> = self.plan.public.iter().map(|&t| w.get_target(t)).collect();
        ensure!(
            p[..P] == *child
                && p[P..]
                    .iter()
                    .copied()
                    .eq(batches.iter().flat_map(|b| b.carry).flat_map(|x| x.0)),
            "child carry"
        );
        let mut secret = Secret::new(
            self.plan
                .private
                .iter()
                .map(|&t| w.try_get_target(t).unwrap_or(F::ZERO)),
        )?;
        drop(w);
        secret.context = Some(Box::new(p.as_slice().try_into()?));
        let tape = self.plan.prove(&p, &secret)?;
        let q = self.plan.query(&p, &tape)?;
        q.check_private(&tape, &secret)?;
        let (messages, claim) = point::audit(child, &tape, &q, &secret)?;
        let gap = gap::narrow::Frame::audit(&p, &tape, &secret, &claim, self.occupied)?;
        drop(secret);
        let bytes_out = gap::public_reader::replay_route(
            &self.plan,
            &p,
            &tape,
            &messages,
            &gap,
            self.occupied,
            |x| self.table.read(x),
        )?;
        drop(gap);
        let proof = data.prove(pw)?;
        ensure!(proof.public_inputs == p);
        let bytes = proof.to_bytes().len();
        data.verify(proof)?;
        let active = slots.iter().filter(|s| s.capture.is_some()).count();
        eprintln!(
            "quartic_circuit parents={active} private_equations={} image_equations={} translated_coefficients={} supplied_coefficients=0 sender_masks=0 source_opening=false",
            3 * active,
            3 * active,
            12 * active
        );
        eprintln!(
            "route_step active={active} rows={N} role2_fri_bytes={bytes} routing_ms={elapsed} total_ms={} private_tensor_reads={} authentication_pending=true",
            clock.elapsed().as_millis(),
            2 * active
        );
        Ok(bytes_out)
    }
}

#[test]
fn complete_shape_fits_domain() -> Result<()> {
    let c = Circuit::build()?;
    let common = &c.data.common;
    let cfg = &common.config;
    ensure!(common.degree() == N && cfg.num_wires == 53 && cfg.num_routed_wires == 49);
    ensure!(
        cfg.zero_knowledge
            && cfg.security_bits == 128
            && cfg.fri_config.num_query_rounds == 22
            && cfg.fri_config.rate_bits == 6
            && cfg.fri_config.proof_of_work_bits == 1
            && cfg.fri_config.cap_height == 0
    );
    ensure!(common.fri_params.reduction_arity_bits == [3; 4]);
    let queries = cfg.fri_config.num_query_rounds;
    let opened = queries * (1 + 2 * (4 * 7 + 8));
    let blind = (2 + opened) + 2 * (4 + opened);
    ensure!(blind == 4828 && blind + c.plan.rows.len() <= N);
    eprintln!("route_profile queries={queries} blind={blind} folds=4 arity=8 final_coefficients=8");

    Ok(())
}

#[test]
fn public_query_reader() -> Result<()> {
    let Ok(id) = std::env::var("KP_TEST_PUBLIC_STATEMENT") else {
        // Regular unit-suite invocation has no parent request.
        let mut empty = std::io::empty();
        ensure!(
            gap::public_reader::public_trace("", &mut empty, |_, _| panic!("empty request"))
                .is_err()
        );
        return Ok(());
    };
    let mut input = std::io::stdin().lock();
    let trace = gap::public_reader::public_trace(&id, &mut input, |expected, bytes| {
        let (_, plan, occupied) = stable()?;
        let routing = Routing::compile(&plan)?;
        gap::public_reader::replay_public(&plan, occupied, expected, bytes, |x| routing.read(x))
    })?;
    eprintln!("quartic_trace={trace}");
    Ok(())
}
