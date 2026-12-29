//! Compile a witness-independent linear graph. A non-linear result is a
//! fresh committed word, never recomputed by the transpose. Each such word
//! has an associated constraint. The advice recipe is only for generation.
use super::{
    kernel::{System, transition},
    *,
};
use plonky2::gates::poseidon2::{Poseidon2Gate, Poseidon2Params};
use reduce::E;
use std::{array::from_fn, sync::OnceLock};
type Id = usize;

#[derive(Clone, Copy)]
enum Hint {
    Input(usize),
    Product(Id, Id),
    Bit(Id, usize),
    Empty(Id),
    Inverse(Id),
}
#[derive(Clone, Copy)]
enum Node {
    Fixed(F),
    Public(usize),
    Word(Hint),
    Add(Id, Id),
    Sub(Id, Id),
    Scale(F, Id),
}
/// Each entry is either a*b=c or four powers of x in the indicated order.
#[derive(Clone, Copy)]
pub(super) enum Row {
    Product(Id, Id, Id),
    Power(Id, [Id; 4]),
}
pub(super) struct Layout {
    nodes: Vec<Node>,
    pub(super) rows: Vec<Row>,
    pub(super) words: usize,
    pub(super) permutations: usize,
}
fn params() -> &'static Poseidon2Params<F, 2> {
    static P: OnceLock<Poseidon2Params<F, 2>> = OnceLock::new();
    P.get_or_init(|| Poseidon2Gate::<F, 2>::new().params().clone())
}

impl Layout {
    pub(super) fn build() -> Self {
        let mut a = Self {
            nodes: vec![Node::Fixed(F::ZERO), Node::Fixed(F::ONE)],
            rows: Vec::new(),
            words: 0,
            permutations: 0,
        };
        let child: Vec<_> = (0..WIDTH).map(|i| a.push(Node::Public(i))).collect();
        let vars: Vec<_> = (0..PRIVATE + 2 * WIDTH)
            .map(|i| a.word(Hint::Input(i)))
            .collect();
        let (w, parents) = vars.split_at(PRIVATE);
        let (own, peer) = parents.split_at(WIDTH);
        let _selectors = transition(
            &mut a,
            &Ports {
                child: &child,
                own,
                peer,
                witness: w,
            },
        );
        a
    }
    fn push(&mut self, n: Node) -> Id {
        let i = self.nodes.len();
        self.nodes.push(n);
        i
    }
    fn word(&mut self, h: Hint) -> Id {
        self.words += 1;
        self.push(Node::Word(h))
    }
    fn seventh(&mut self, x: Id, c: F) -> Id {
        let k = self.c(c);
        let x = self.plus(x, k);
        let u = self.word(Hint::Product(x, x));
        let v = self.word(Hint::Product(u, x));
        let w = self.word(Hint::Product(u, u));
        let z = self.word(Hint::Product(v, w));
        self.rows.push(Row::Power(x, [u, v, w, z]));
        z
    }
    fn external(&mut self, state: &mut [Id; 12]) {
        for block in state.as_chunks_mut::<4>().0 {
            let x = *block;
            let sum = self.sum(&x);
            for j in 0..4 {
                let extra = self.scale(F::TWO, x[(j + 1) % 4]);
                let v = self.plus(sum, x[j]);
                block[j] = self.plus(v, extra);
            }
        }
        for j in 0..4 {
            let t = self.sum(&[state[j], state[j + 4], state[j + 8]]);
            for i in [j, j + 4, j + 8] {
                state[i] = self.plus(state[i], t);
            }
        }
    }
    /// Produce the secret assignment once. Only the non-linear checkpoints
    /// and boundary inputs go into the sealed vector.
    pub(super) fn fill(&self, p: &Ports<'_, F>) -> Result<(Private, Private)> {
        ensure!(
            p.child.len() == WIDTH
                && p.own.len() == WIDTH
                && p.peer.len() == WIDTH
                && p.witness.len() == PRIVATE
        );
        let mut wire = Private(Vec::with_capacity(self.nodes.len()));
        let mut secret = Private(Vec::with_capacity(self.words + 2 * reduce::MASKS));
        for &n in &self.nodes {
            let v = &wire.0;
            let x = match n {
                Node::Fixed(c) => c,
                Node::Public(i) => p.child[i],
                Node::Add(a, b) => v[a] + v[b],
                Node::Sub(a, b) => v[a] - v[b],
                Node::Scale(c, b) => c * v[b],
                Node::Word(h) => {
                    let y = match h {
                        Hint::Input(i) if i < PRIVATE => p.witness[i],
                        Hint::Input(i) if i < PRIVATE + WIDTH => p.own[i - PRIVATE],
                        Hint::Input(i) => p.peer[i - PRIVATE - WIDTH],
                        Hint::Product(a, b) => v[a] * v[b],
                        Hint::Bit(a, k) => F::from_bool((v[a].to_canonical_u64() >> k) & 1 != 0),
                        Hint::Empty(a) => F::from_bool(v[a] == F::ZERO),
                        Hint::Inverse(a) => v[a].try_inverse().unwrap_or(F::ZERO),
                    };
                    secret.0.push(y);
                    y
                }
            };
            wire.0.push(x);
        }
        Ok((wire, secret))
    }
    pub(super) fn exact(&self, v: &[F]) -> Result<()> {
        ensure!(v.len() == self.nodes.len(), "monetary assignment width");
        for &row in &self.rows {
            match row {
                Row::Product(a, b, c) => ensure!(v[a] * v[b] == v[c], "monetary product"),
                Row::Power(x, [u, y, w, z]) => ensure!(
                    v[u] == v[x] * v[x]
                        && v[y] == v[x] * v[u]
                        && v[w] == v[u] * v[u]
                        && v[z] == v[y] * v[w],
                    "monetary power"
                ),
            }
        }
        Ok(())
    }
    pub(super) fn empty_weights(&self) -> Vec<E> {
        vec![E::ZERO; self.nodes.len()]
    }
    /// Starting at the mixed terminal coefficients, resolve every affine
    /// instruction backwards. A private word stops the walk even when its
    /// generation hint refers to other wires.
    pub(super) fn pull(&self, public: &[F], mut w: Vec<E>) -> Result<(E, Vec<E>)> {
        ensure!(public.len() == WIDTH && w.len() == self.nodes.len());
        let mut known = E::ZERO;
        let mut out = Vec::with_capacity(self.words + 2 * reduce::MASKS);
        for (i, &n) in self.nodes.iter().enumerate().rev() {
            let z = w[i];
            match n {
                Node::Fixed(c) => known += z * E::from(c),
                Node::Public(j) => known += z * E::from(public[j]),
                Node::Add(a, b) => {
                    w[a] += z;
                    w[b] += z;
                }
                Node::Sub(a, b) => {
                    w[a] += z;
                    w[b] -= z;
                }
                Node::Scale(c, b) => w[b] += z * E::from(c),
                Node::Word(_) => out.push(z),
            }
        }
        out.reverse();
        ensure!(out.len() == self.words);
        Ok((known, out))
    }
}
impl System for Layout {
    type X = Id;
    fn c(&mut self, v: F) -> Id {
        if v == F::ZERO {
            0
        } else if v == F::ONE {
            1
        } else {
            self.push(Node::Fixed(v))
        }
    }
    fn plus(&mut self, x: Id, y: Id) -> Id {
        self.push(Node::Add(x, y))
    }
    fn minus(&mut self, x: Id, y: Id) -> Id {
        self.push(Node::Sub(x, y))
    }
    fn times(&mut self, x: Id, y: Id) -> Id {
        let z = self.word(Hint::Product(x, y));
        self.rows.push(Row::Product(x, y, z));
        z
    }
    fn scale(&mut self, c: F, x: Id) -> Id {
        self.push(Node::Scale(c, x))
    }
    fn require_zero(&mut self, x: Id) {
        self.rows.push(Row::Product(x, 1, 0));
    }
    fn when(&mut self, b: Id, x: Id, y: Id) {
        let diff = self.minus(x, y);
        self.rows.push(Row::Product(b, diff, 0));
    }
    fn empty(&mut self, x: Id) -> Id {
        let b = self.word(Hint::Empty(x));
        let inv = self.word(Hint::Inverse(x));
        let rhs = self.minus(1, b);
        self.rows.push(Row::Product(x, b, 0));
        self.rows.push(Row::Product(x, inv, rhs));
        self.rows.push(Row::Product(b, inv, 0));
        b
    }
    fn bits(&mut self, x: Id, n: usize) -> Vec<Id> {
        let bits: Vec<_> = (0..n)
            .map(|i| {
                let b = self.word(Hint::Bit(x, i));
                self.rows.push(Row::Product(b, b, b));
                b
            })
            .collect();
        let sum = self.pack(&bits);
        self.same(sum, x);
        bits
    }
    fn perm(&mut self, mut state: [Id; 12], swap: Id) -> [Id; 12] {
        let p = params();
        self.permutations += 1;
        if swap != 0 {
            for j in 0..4 {
                let d = self.minus(state[j + 4], state[j]);
                let t = self.times(swap, d);
                state[j] = self.plus(state[j], t);
                state[j + 4] = self.minus(state[j + 4], t);
            }
        }
        self.external(&mut state);
        for (i, rounds) in [&p.ext_init, &p.ext_term].into_iter().enumerate() {
            if i == 1 {
                for &c in &p.int_rc {
                    state[0] = self.seventh(state[0], c);
                    let s = self.sum(&state);
                    state = from_fn(|j| {
                        let v = self.scale(p.diag[j], state[j]);
                        self.plus(v, s)
                    });
                }
            }
            for rc in rounds {
                state = from_fn(|j| self.seventh(state[j], rc[j]));
                self.external(&mut state);
            }
        }
        state
    }
}
