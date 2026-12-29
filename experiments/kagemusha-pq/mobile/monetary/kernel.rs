//! One monetary relation interpreted over either recursive targets or affine wires.
//! The program has a fixed shape. Operations, bits, history routes and Lamport
//! choices never select Rust control flow.
use super::*;
use plonky2::{
    hash::{hashing::PlonkyPermutation, poseidon2::Poseidon2Permutation},
    plonk::config::AlgebraicHasher,
};
use std::array::from_fn;

pub(super) trait System {
    type X: Copy;
    fn c(&mut self, v: F) -> Self::X;
    fn plus(&mut self, x: Self::X, y: Self::X) -> Self::X;
    fn minus(&mut self, x: Self::X, y: Self::X) -> Self::X;
    fn times(&mut self, x: Self::X, y: Self::X) -> Self::X;
    fn scale(&mut self, k: F, x: Self::X) -> Self::X;
    fn bits(&mut self, x: Self::X, n: usize) -> Vec<Self::X>;
    fn empty(&mut self, x: Self::X) -> Self::X;
    fn require_zero(&mut self, x: Self::X);
    fn perm(&mut self, state: [Self::X; 12], swap: Self::X) -> [Self::X; 12];
    fn lit(&mut self, v: u32) -> Self::X {
        self.c(F::from_canonical_u32(v))
    }
    fn sum(&mut self, x: &[Self::X]) -> Self::X {
        let z = self.lit(0);
        x.iter().fold(z, |s, &x| self.plus(s, x))
    }
    fn same(&mut self, x: Self::X, y: Self::X) {
        let v = self.minus(x, y);
        self.require_zero(v);
    }
    fn when(&mut self, b: Self::X, x: Self::X, y: Self::X) {
        let v = self.minus(x, y);
        let u = self.times(b, v);
        self.require_zero(u);
    }
    fn pick(&mut self, b: Self::X, x: Self::X, y: Self::X) -> Self::X {
        let d = self.minus(x, y);
        let v = self.times(b, d);
        self.plus(v, y)
    }
    fn test(&mut self, x: Self::X, v: u32) -> Self::X {
        let k = self.lit(v);
        let d = self.minus(x, k);
        self.empty(d)
    }
    fn pack(&mut self, b: &[Self::X]) -> Self::X {
        let mut v = self.lit(0);
        for &x in b.iter().rev() {
            let t = self.plus(v, v);
            v = self.plus(t, x);
        }
        v
    }
}

impl System for B {
    type X = Target;
    fn c(&mut self, v: F) -> Target {
        self.constant(v)
    }
    fn plus(&mut self, x: Target, y: Target) -> Target {
        self.add(x, y)
    }
    fn minus(&mut self, x: Target, y: Target) -> Target {
        self.sub(x, y)
    }
    fn times(&mut self, x: Target, y: Target) -> Target {
        self.mul(x, y)
    }
    fn scale(&mut self, k: F, x: Target) -> Target {
        self.mul_const(k, x)
    }
    fn bits(&mut self, x: Target, n: usize) -> Vec<Target> {
        self.split_le(x, n).into_iter().map(|b| b.target).collect()
    }
    fn empty(&mut self, x: Target) -> Target {
        let z = self.zero();
        self.is_equal(x, z).target
    }
    fn require_zero(&mut self, x: Target) {
        self.assert_zero(x)
    }
    fn perm(&mut self, state: [Target; 12], swap: Target) -> [Target; 12] {
        let p = H::permute_swapped(
            Poseidon2Permutation::new(state),
            BoolTarget::new_unsafe(swap),
            self,
        );
        from_fn(|i| p.as_ref()[i])
    }
    fn same(&mut self, x: Target, y: Target) {
        self.connect(x, y)
    }
    fn when(&mut self, b: Target, x: Target, y: Target) {
        self.conditional_assert_eq(b, x, y)
    }
    fn pick(&mut self, b: Target, x: Target, y: Target) -> Target {
        self.select(BoolTarget::new_unsafe(b), x, y)
    }
    fn pack(&mut self, b: &[Target]) -> Target {
        self.le_sum(b.iter().copied().map(BoolTarget::new_unsafe))
    }
}

fn digest<A: System>(a: &mut A, domain: u32, parts: &[&[A::X]]) -> [A::X; 4] {
    let zero = a.lit(0);
    let mut inputs = vec![a.lit(domain)];
    for part in parts {
        inputs.extend_from_slice(part);
    }
    let mut state = [zero; 12];
    for block in inputs.chunks(8) {
        state[..block.len()].copy_from_slice(block);
        state = a.perm(state, zero);
    }
    read(&state, 0)
}
fn ordered<A: System>(a: &mut A, b: A::X, x: [A::X; 4], y: [A::X; 4]) -> [A::X; 8] {
    let mut out = [x[0]; 8];
    for j in 0..4 {
        let d = a.minus(y[j], x[j]);
        let u = a.times(b, d);
        out[j] = a.plus(x[j], u);
        out[j + 4] = a.minus(y[j], u);
    }
    out
}
fn bind<A: System>(a: &mut A, b: A::X, x: [A::X; 4], y: [A::X; 4]) {
    for j in 0..4 {
        a.when(b, x[j], y[j]);
    }
}

fn enrolled<A: System>(a: &mut A, slot: A::X, bits: &[A::X], p: &[A::X]) -> [A::X; 4] {
    let secret = read(p, SECRET);
    let owner = digest(a, OWNER, &[&secret]);
    let allowance = read(p, ALLOWANCE);
    for x in allowance {
        a.bits(x, 32);
    }
    let mut node = digest(
        a,
        LEAF,
        &[
            &read(p, SCOPE),
            &[slot],
            &owner,
            &read(p, ACCOUNT),
            &allowance,
            &read(p, TREE),
        ],
    );
    for (i, &bit) in bits.iter().enumerate() {
        let pair = ordered(a, bit, node, read(p, PATH + 4 * i));
        node = digest(a, NODE, &[&pair]);
    }
    node
}

/// A 34-bit unsigned split implements the signed carry. Raw fees are
/// authenticated on both sides, with a negative coefficient only on Send.
fn balance<A: System>(a: &mut A, op: [A::X; 5], p: &[A::X]) -> [A::X; 4] {
    let [boot, load, send, _, exit] = op;
    let old = read(p, OLD);
    let amount = read(p, AMOUNT);
    let fee = read(p, FEE);
    let debit = a.plus(send, exit);
    let no_fee = a.plus(boot, load);
    let no_fee = a.plus(no_fee, exit);
    let zero = a.lit(0);
    let bias = a.lit(2);
    let offset = a.c(F::from_canonical_u64((2u64 << 32) - 2));
    for v in old.into_iter().chain(amount).chain(fee) {
        a.bits(v, 32);
    }
    let sum = a.sum(&amount);
    let empty = a.empty(sum);
    a.same(empty, boot);
    let sum = a.sum(&old);
    let initial = a.plus(boot, load);
    a.when(initial, sum, zero);
    let sum = a.sum(&fee);
    a.when(no_fee, sum, zero);
    let mut carry = bias;
    let next = from_fn(|j| {
        a.when(load, amount[j], p[ALLOWANCE + j]);
        let twice = a.plus(amount[j], amount[j]);
        let charge = a.plus(twice, fee[j]);
        let adjust = a.times(debit, charge);
        let change = a.minus(amount[j], adjust);
        let start = a.plus(old[j], offset);
        let total = a.plus(start, carry);
        let total = a.plus(total, change);
        let split = a.bits(total, 34);
        carry = a.pack(&split[32..]);
        let limb = a.pack(&split[..32]);
        a.when(exit, limb, zero);
        limb
    });
    a.same(carry, bias);
    next
}

/// When inserting, both inherited values must vanish. Else t = +1,
/// -1 or 0 routes an own-only, peer-only or shared cell respectively.
/// An empty cell may have any of those descriptions. All four coordinates
/// must follow the same route, and neither parent's occupancy is guessed.
fn histories<A: System>(
    a: &mut A,
    io: &Ports<'_, A::X>,
    active: A::X,
    receive: A::X,
    index: &[A::X],
) {
    let one = a.lit(1);
    let zero = a.lit(0);
    let mut hot = [zero; COUNT];
    hot[0] = one;
    for (j, &bit) in index.iter().enumerate() {
        for k in 0..1 << j {
            let upper = a.times(bit, hot[k]);
            hot[k] = a.minus(hot[k], upper);
            hot[k + (1 << j)] = upper;
        }
    }
    let mut inserted = [zero; 4];
    for (i, e) in hot.into_iter().enumerate() {
        let t = io.witness[ROUTES + i];
        let u = a.times(t, t);
        let keep = a.minus(one, e);
        let diff = a.minus(u, keep);
        let check = a.times(t, diff);
        a.require_zero(check);
        let minus = a.minus(u, t);
        let plus = a.plus(u, t);
        let left = a.scale(F::TWO.inverse(), minus);
        let right = a.scale(F::TWO.inverse(), plus);
        let alpha = a.minus(keep, left);
        let beta = a.minus(keep, right);
        for (j, ins) in inserted.iter_mut().enumerate() {
            let k = HISTORY + 4 * i + j;
            let h = io.child[k];
            let x = a.times(alpha, h);
            let y = a.times(beta, h);
            let local = a.times(active, io.own[k]);
            let remote = a.times(receive, io.peer[k]);
            a.same(x, local);
            a.same(y, remote);
            let add = a.times(e, h);
            *ins = a.plus(*ins, add);
        }
    }
    let mut vacant = one;
    for (v, h) in inserted.into_iter().zip(read(io.child, HEAD)) {
        a.same(v, h);
        let b = a.empty(h);
        vacant = a.times(vacant, b);
    }
    a.require_zero(vacant);
}

fn authorize<A: System>(a: &mut A, seq: A::X, bits: &[A::X], io: &Ports<'_, A::X>) {
    let message = digest(a, INTENT, &[io.child]);
    let zero = a.lit(0);
    let key = a.lit(202);
    let mut state = [zero; 12];
    state[..2].copy_from_slice(&[key, seq]);
    state = a.perm(state, zero);
    for (j, x) in message.into_iter().enumerate() {
        let row = a.bits(x, 64);
        let lo = a.pack(&row[..32]);
        let hi = a.pack(&row[32..]);
        let boundary = a.test(hi, u32::MAX);
        a.when(boundary, lo, zero);
        for (k, bit) in row.into_iter().enumerate() {
            let pos = j * 64 + k;
            let at = a.lit(pos as u32);
            let base = PAIRS + 8 * pos;
            let public = digest(a, 201, &[&[seq, at, bit], &read(io.witness, base)]);
            state[..4].copy_from_slice(&public);
            state[4..8].copy_from_slice(&read(io.witness, base + 4));
            state = a.perm(state, bit);
        }
    }
    let mut node = read(&state, 0);
    for (i, &bit) in bits.iter().enumerate() {
        let pair = ordered(a, bit, node, read(io.witness, AUTH_PATH + 4 * i));
        let depth = a.lit(i as u32);
        node = digest(a, 203, &[&[depth], &pair]);
    }
    for (v, r) in node.into_iter().zip(read(io.witness, TREE)) {
        a.same(v, r);
    }
}

/// Bind the advertised predecessor to its occupied row and operation.
/// Both complete cyclic verifiers run independently of this projection.
fn parent<A: System>(a: &mut A, p: &[A::X], enabled: A::X) {
    let zero = a.lit(0);
    let one = a.lit(1);
    let slot = a.times(enabled, p[SLOT]);
    let seq = a.times(enabled, p[SEQ]);
    let mut bits = a.bits(seq, 3);
    bits.extend(a.bits(slot, 2));
    let mut hot = [zero; COUNT];
    hot[0] = one;
    for (j, bit) in bits.into_iter().enumerate() {
        for k in 0..1 << j {
            let hi = a.times(hot[k], bit);
            hot[k] = a.minus(hot[k], hi);
            hot[k + (1 << j)] = hi;
        }
    }
    let boot = a.test(p[OP], BOOT);
    let first = a.empty(seq);
    a.when(enabled, first, boot);
    let mut prior = [zero; 4];
    for j in 0..4 {
        let mut actual = zero;
        for (i, &e) in hot.iter().enumerate() {
            let at = a.times(e, p[HISTORY + 4 * i + j]);
            actual = a.plus(actual, at);
            if i % history::EVENTS != 0 {
                let prev = a.times(e, p[HISTORY + 4 * (i - 1) + j]);
                prior[j] = a.plus(prior[j], prev);
            }
        }
        a.when(enabled, actual, p[HEAD + j]);
    }
    let event = digest(a, STEP, &[&prior, &[p[OP]], &read(p, TAG)]);
    bind(a, enabled, event, read(p, EVENT));
}

/// Input order is fixed by the issuer and the proof transport. Each active
/// parent row here is also an input to its own cyclic proof verifier.
pub(super) fn transition<A: System>(a: &mut A, io: &Ports<'_, A::X>) -> [A::X; 2] {
    let s = io.child;
    let p = io.witness;
    let own = io.own;
    let peer = io.peer;
    let zero = a.lit(0);
    let one = a.lit(1);
    let op = [BOOT, LOAD, SEND, RECEIVE, REDEEM].map(|code| a.test(s[OP], code));
    let [boot, load, send, receive, exit] = op;
    let selected = a.sum(&op);
    a.same(selected, one);
    let active = a.minus(one, boot);
    parent(a, own, active);
    parent(a, peer, receive);
    let payment = a.plus(send, receive);
    let slot = s[SLOT];
    let seq = s[SEQ];
    let wallet = a.bits(slot, 2);
    let index = a.bits(seq, 3);
    let root = enrolled(a, slot, &wallet, p);
    for (x, y) in root.into_iter().zip(read(s, ROOT)) {
        a.same(x, y);
    }
    bind(a, active, root, read(own, ROOT));
    bind(a, receive, root, read(peer, ROOT));
    a.when(active, slot, own[SLOT]);
    let closed = a.test(own[OP], REDEEM);
    a.when(active, closed, zero);
    let next = a.plus(own[SEQ], one);
    let next = a.times(active, next);
    a.same(seq, next);
    let last = a.test(seq, (history::EVENTS - 1) as u32);
    a.when(last, exit, one);
    a.when(load, own[OP], zero);
    let prev = read(own, HEAD).map(|x| a.times(active, x));
    let old = digest(
        a,
        STATE,
        &[
            &root,
            &read(p, SECRET),
            &[slot, own[SEQ]],
            &read(p, OLD),
            &read(own, EVENT),
        ],
    );
    bind(a, active, prev, old);
    let other = p[OTHER];
    a.bits(other, 2);
    let diff = a.minus(other, slot);
    let same = a.empty(diff);
    a.when(payment, same, zero);
    let sender = a.pick(receive, other, slot);
    let recipient = a.pick(receive, slot, other);
    let open = read(p, OPEN);
    bind(a, receive, open, prev);
    bind(a, exit, open, read(p, ACCOUNT));
    let terms = digest(
        a,
        TRANSFER,
        &[
            &root,
            &[sender, recipient],
            &open,
            &read(p, NONCE),
            &read(p, AMOUNT),
            &read(p, FEE),
        ],
    );
    let kind = a.lit(SEND);
    a.when(receive, peer[OP], kind);
    a.when(receive, peer[SLOT], other);
    bind(a, receive, terms, read(peer, TAG));
    let credit = digest(a, CREDIT, &[&read(peer, HEAD), &terms]);
    let redeem = digest(a, EXIT, &[&root, &[slot], &open, &read(p, AMOUNT)]);
    let tag = read(s, TAG);
    for j in 0..4 {
        let x = a.times(send, terms[j]);
        let y = a.times(receive, credit[j]);
        let z = a.times(exit, redeem[j]);
        let v = a.sum(&[x, y, z]);
        a.same(tag[j], v);
    }
    let new = balance(a, op, p);
    let event = digest(a, STEP, &[&prev, &[s[OP]], &tag]);
    let head = digest(
        a,
        STATE,
        &[&root, &read(p, SECRET), &[slot, seq], &new, &event],
    );
    for j in 0..4 {
        a.same(s[HEAD + j], head[j]);
        a.same(s[EVENT + j], event[j]);
    }
    let mut location = index.clone();
    location.extend_from_slice(&wallet);
    histories(a, io, active, receive, &location);
    authorize(a, seq, &index, io);
    [active, receive]
}
