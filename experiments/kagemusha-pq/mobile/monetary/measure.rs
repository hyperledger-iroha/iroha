//! Test-only two-slot subcircuit. Recompute both weighted query targets on
//! the real parent tapes from the same test thread. This never supplies a
//! verdict for the linear reads, a wallet transaction or either parent.
//! TODO: add a private opening verifier bound to all the query coefficients.
use super::*;
use plonky2::{
    hash::hash_types::HashOutTarget,
    iop::{challenger::RecursiveChallenger, ext_target::ExtensionTarget, witness::WitnessWrite},
    plonk::vars::EvaluationTargets,
};
use std::cell::RefCell;
type X = ExtensionTarget<2>;
type RcFs = RecursiveChallenger<F, H, 2>;

struct Input {
    public: [Target; P],
    digest: [Target; 8],
    rounds: [[X; D]; R],
    wires: [X; W],
}
struct Capture {
    public: Vec<F>,
    tape: Tape,
    target: E,
}
impl Input {
    fn allocate(b: &mut B) -> Self {
        Self {
            public: from_fn(|_| b.add_virtual_target()),
            digest: from_fn(|_| b.add_virtual_target()),
            rounds: from_fn(|_| from_fn(|_| b.add_virtual_extension_target())),
            wires: from_fn(|_| b.add_virtual_extension_target()),
        }
    }
    fn assign(&self, pw: &mut PartialWitness<F>, c: &Capture) -> Result<()> {
        ensure!(c.public.len() == P);
        for (&id, &x) in self
            .public
            .iter()
            .zip(&c.public)
            .chain(self.digest.iter().zip(&c.tape.digest))
        {
            pw.set_target(id, x)?;
        }
        for (&id, &x) in self
            .rounds
            .iter()
            .flatten()
            .zip(c.tape.rounds.iter().flatten())
            .chain(self.wires.iter().zip(&c.tape.wires))
        {
            pw.set_extension_target(id, x)?;
        }
        Ok(())
    }
    fn fixed(&self, b: &mut B, g: &Plan, id: u32) -> Target {
        if id & FIX != 0 {
            b.constant(g.fixed[(id ^ FIX) as usize])
        } else {
            self.public[(id ^ PUB) as usize]
        }
    }
}

// The slot order and all selector/constant data come from the pinned plan.
// These folds use no witness-supplied table evaluation.
fn column(b: &mut B, g: &Plan, r: &[X; R], mut entry: impl FnMut(&mut B, &Row) -> Target) -> X {
    let z = b.zero_extension();
    let mut values = vec![z; N];
    for (out, row) in values.iter_mut().zip(&g.rows) {
        let x = entry(b, row);
        *out = b.convert_to_ext(x);
    }
    for (i, &x) in r.iter().enumerate() {
        for j in 0..N >> (i + 1) {
            let (a, d) = (values[2 * j], values[2 * j + 1]);
            values[j] = if a == d {
                a
            } else {
                let v = b.sub_extension(d, a);
                b.mul_add_extension(x, v, a)
            };
        }
    }
    values[0]
}
fn draw(b: &mut B, fs: &mut RcFs, guard: &mut X) -> X {
    let x = fs.get_extension_challenge(b);
    let one = b.one_extension();
    let d = b.sub_extension(x, one);
    let m = b.mul_extension(d, x);
    *guard = b.mul_extension(*guard, m);
    x
}
fn slot(b: &mut B, g: &Plan) -> (Input, X) {
    let entry = b.num_gates();
    let vars = Input::allocate(b);
    for &(j, id) in &g.aliases {
        let x = vars.fixed(b, g, id);
        b.connect(vars.public[j], x);
    }
    for x in vars.digest {
        b.range_check(x, 48);
    }
    let mut fs = RcFs::new(b);
    let domain = (*b"KP/ALL-GATES/MASKED/1").map(|v| b.constant(F::from_canonical_u8(v)));
    fs.observe_elements(&domain);
    fs.observe_elements(&vars.public);
    fs.observe_elements(&vars.digest);
    let mut guard = b.one_extension();
    let t = draw(b, &mut fs, &mut guard);
    let beta: [X; R] = from_fn(|_| draw(b, &mut fs, &mut guard));
    let z = b.zero_extension();
    let mut y = z;
    let r: [X; R] = from_fn(|i| {
        fs.observe_extension_elements(&vars.rounds[i]);
        let x = draw(b, &mut fs, &mut guard);
        let mut a = z;
        let mut total = z;
        for &c in vars.rounds[i].iter().rev() {
            a = b.mul_add_extension(a, x, c);
            total = b.add_extension(total, c);
        }
        let adj = b.mul_extension(beta[i], total);
        let advance = b.mul_add_extension(a, x, y);
        y = b.sub_extension(advance, adj);
        x
    });
    fs.observe_extension_elements(&vars.wires);
    let gamma: [X; W] = from_fn(|_| draw(b, &mut fs, &mut guard));
    let inv = b.inverse_extension(guard);
    let chk = b.mul_extension(inv, guard);
    let one = b.one_extension();
    b.connect_extension(chk, one);
    let after = b.num_gates();
    let selectors: [X; K] =
        from_fn(|k| column(b, g, &r, |b, a| b.constant(F::from_bool(a.k == k))));
    let constants: [X; 2] = from_fn(|k| column(b, g, &r, |b, a| b.constant(a.c[k])));
    let fixed = b.num_gates();
    let mut out = z;
    let zero = b.zero();
    for (gate, s) in g.kinds.iter().zip(selectors) {
        let vals = gate.0.eval_unfiltered_circuit(
            b,
            EvaluationTargets {
                local_constants: &constants,
                local_wires: &vars.wires,
                public_inputs_hash: &HashOutTarget {
                    elements: [zero; 4],
                },
            },
        );
        assert_eq!(vals.len(), gate.0.num_constraints());
        let mixed = vals
            .into_iter()
            .rev()
            .fold(z, |a, v| b.mul_add_extension(a, t, v));
        out = b.mul_add_extension(s, mixed, out);
    }
    let gates = b.num_gates();
    let mut result = b.sub_extension(y, out);
    for j in 0..W {
        let known = column(b, g, &r, |b, a| {
            let id = a.src[j];
            if id < PUB { zero } else { vars.fixed(b, g, id) }
        });
        let delta = b.sub_extension(vars.wires[j], known);
        result = b.mul_add_extension(gamma[j], delta, result);
    }
    eprintln!(
        "whole_slot transcript={} fixed={} residuals={} known_and_mix={} total={} authentication_pending=true",
        after - entry,
        fixed - after,
        gates - fixed,
        b.num_gates() - gates,
        b.num_gates() - entry
    );
    (vars, result)
}
fn two_slots(g: &Plan, captures: [&Capture; 2]) -> Result<()> {
    let mut b = super::super::builder(2);
    let mut pw = PartialWitness::new();
    let mut expected = Vec::new();
    for c in captures {
        let (vars, out) = slot(&mut b, g);
        vars.assign(&mut pw, c)?;
        b.register_public_inputs(&vars.public);
        b.register_public_inputs(&vars.digest);
        for x in vars.rounds.iter().flatten().chain(&vars.wires) {
            b.register_public_inputs(&x.0);
        }
        b.register_public_inputs(&out.0);
        expected.extend_from_slice(&c.public);
        expected.extend(c.tape.digest);
        for x in c.tape.rounds.iter().flatten().chain(&c.tape.wires) {
            expected.extend(x.0);
        }
        expected.extend(c.target.0);
    }
    let gates = b.num_gates();
    eprintln!(
        "whole_pair starting_gates={gates} public={} authentication_pending=true",
        expected.len()
    );
    let data = b.build::<Config>();
    let degree = data.common.degree();
    let proof = data.prove(pw)?;
    ensure!(
        proof.public_inputs == expected,
        "paired public transformations differ"
    );
    let bytes = proof.to_bytes().len();
    data.verify(proof)?;
    eprintln!(
        "whole_pair checked=true gates={gates} rows={degree} proof_bytes={bytes} authentication_pending=true"
    );
    Ok(())
}
thread_local! {
    static CAPTURES: RefCell<(bool,Vec<Capture>)>=const{RefCell::new((false,Vec::new()))};
}
// The wallet test runs all operations on one thread. Each captured parent
// was proved and verified by the wallet before appearing as a parent.
pub(super) fn observe(
    g: &Plan,
    p: &[F],
    tape: &Tape,
    target: E,
    parents: [Option<&super::super::Proof>; 2],
) -> Result<()> {
    CAPTURES.with(|state| {
        let mut state = state.borrow_mut();
        if state.0 {
            return Ok(());
        }
        if let [Some(a), Some(b)] = parents {
            let find = |proof: &super::super::Proof| {
                state
                    .1
                    .iter()
                    .find(|x| x.public == proof.public_inputs)
                    .ok_or_else(|| anyhow::anyhow!("missing genuine parent capture"))
            };
            let left = find(a)?;
            let right = find(b)?;
            ensure!(left.public != right.public);
            two_slots(g, [left, right])?;
            state.1.clear();
            state.0 = true;
        } else {
            ensure!(state.1.len() < 32);
            state.1.push(Capture {
                public: p.to_vec(),
                tape: tape.clone(),
                target,
            });
        }
        Ok(())
    })
}
