//! Share products of normalized axes throughout the projection.
//! Every computed node represents value times a square-free monomial.
//! The low branch of a binary line supplies its common factor. A high
//! branch alone can set one bit instead of allocating a product gate.
use super::*;

#[derive(Clone, Copy)]
struct Scaled {
    value: X,
    mask: u64,
}
struct Products {
    // Both arrays refer to constrained targets. Every normalized axis
    // must be nonzero for cancellation to be legal.
    pos: [X; R + AXES],
    neg: [X; R + AXES],
    unit: X,
    cache: HashMap<(u64, u64), X>,
}

impl Products {
    fn new(b: &mut B, pos: [X; R + AXES]) -> Self {
        let unit = b.one_extension();
        let neg = pos.map(|x| {
            let y = b.inverse_extension(x);
            let v = b.mul_extension(x, y);
            b.connect_extension(v, unit);
            y
        });
        Self {
            pos,
            neg,
            unit,
            cache: HashMap::new(),
        }
    }

    fn get(&mut self, b: &mut B, high: u64, low: u64) -> X {
        let p = high & !low;
        let n = low & !high;
        let mask = p | n;
        if mask == 0 {
            return self.unit;
        }
        if mask.is_power_of_two() {
            let i = mask.trailing_zeros() as usize;
            return if n == 0 { self.pos[i] } else { self.neg[i] };
        }
        if let Some(&x) = self.cache.get(&(p, n)) {
            return x;
        }
        // Split near the middle of the occupied interval. The recursion
        // depends only on static routing indices.
        let bit = (mask.trailing_zeros() + 64 - mask.leading_zeros()) / 2;
        let left = (1u64 << bit) - 1;
        let a = self.get(b, p & left, n & left);
        let c = self.get(b, p & !left, n & !left);
        let result = b.mul_extension(a, c);
        self.cache.insert((p, n), result);
        result
    }
}

pub(super) fn render(
    b: &mut B,
    program: &Program,
    inputs: Vec<X>,
    axes: [X; R + AXES],
) -> [[X; BUCKETS]; 2] {
    let start = b.num_gates();
    let mut factors = Products::new(b, axes);
    let mut values = Vec::with_capacity(inputs.capacity());
    values.extend(inputs.into_iter().map(|value| Scaled { value, mask: 0 }));
    let mut skipped = 0;
    for &op in &program.code {
        let get = |id: Id| values[id as usize];
        let node = match op {
            Op::Sum(a, d) => {
                let x = get(a);
                let y = get(d);
                assert_eq!((x.mask, y.mask), (0, 0));
                Scaled {
                    value: b.add_extension(x.value, y.value),
                    mask: 0,
                }
            }
            Op::Line(a, d, j) => {
                let x = get(a);
                let y = get(d);
                let bit = 1u64 << j;
                assert_eq!((x.mask | y.mask) & bit, 0);
                let high = y.mask | bit;
                if a == 0 {
                    skipped += 1;
                    Scaled {
                        value: y.value,
                        mask: high,
                    }
                } else {
                    let t = factors.get(b, high, x.mask);
                    Scaled {
                        value: b.mul_add_extension(t, y.value, x.value),
                        mask: x.mask,
                    }
                }
            }
        };
        values.push(node);
    }
    let roots = program.roots.map(|row| {
        row.map(|id| {
            let t = values[id as usize];
            let scale = factors.get(b, t.mask, 0);
            b.mul_extension(scale, t.value)
        })
    });
    eprintln!(
        "projection_products skipped={skipped} distinct_composites={} graph_gates={}",
        factors.cache.len(),
        b.num_gates() - start
    );
    roots
}

#[test]
fn cancellation_and_root_restoration() -> Result<()> {
    let mut b = crate::recursive::builder(2);
    let mut pw = PartialWitness::new();
    let axes = from_fn(|_| b.add_virtual_extension_target());
    let mut plain = Vec::new();
    for (i, id) in axes.iter().enumerate() {
        let v = QuadraticExtension([F::from_canonical_usize(i + 2), F::ONE]);
        pw.set_extension_target(*id, v)?;
        plain.push(v);
    }
    let mut p = Program {
        base: [0; 3],
        roots: [[0; BUCKETS]; 2],
        code: Vec::new(),
    };
    let sum = p.push(Op::Sum(1, 2));
    let low = p.push(Op::Line(0, sum, 0));
    let high = p.push(Op::Line(0, 2, 1));
    let both = p.push(Op::Line(low, high, 32));
    let again = p.push(Op::Line(0, both, 7));
    p.roots[0][0] = again;
    p.roots[1][0] = both;
    let mut inputs = vec![b.zero_extension(); COEFF];
    inputs[1] = b.constant_extension(E::ONE);
    inputs[2] = b.constant_extension(E::TWO);
    let roots = render(&mut b, &p, inputs, axes);
    for row in roots {
        b.register_public_inputs(&row[0].0);
    }
    let want = plain[0] * (E::ONE + E::TWO) + plain[32] * plain[1] * E::TWO;
    let data = b.build::<Config>();
    let witness = generate_partial_witness::<F, Config, 2>(pw, &data.prover_only, &data.common)?;
    for (row, value) in roots.iter().zip([want * plain[7], want]) {
        ensure!(witness.get_extension_target(row[0]) == value);
    }
    Ok(())
}
