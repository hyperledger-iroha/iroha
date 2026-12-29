//! Private monetary transition compiled into the live two-parent experiment
//! and into a separate, witness-local quadratic reduction. Only the cyclic
//! circuit supplies recipient authentication.
use super::*;
use plonky2::iop::witness::WitnessWrite;
use zeroize::Zeroize;
mod direct_lattice;
mod graph;
mod kernel;
mod reduce;
#[cfg(test)]
mod tests;

const SECRET: usize = 0;
const ACCOUNT: usize = 4;
const SCOPE: usize = 8;
const ALLOWANCE: usize = 12;
const TREE: usize = 16;
const PATH: usize = 20;
const OTHER: usize = 28;
const OPEN: usize = 29;
const NONCE: usize = 33;
const OLD: usize = 37;
const AMOUNT: usize = 41;
const FEE: usize = 45;
const PAIRS: usize = 49;
const AUTH_PATH: usize = PAIRS + 256 * 8;
const ROUTES: usize = AUTH_PATH + 12;
const PRIVATE: usize = ROUTES + COUNT;
const _: () =
    assert!(WIDTH == 147 && PRIVATE == 2141 && history::WALLETS == 4 && history::EVENTS == 8);

fn read<X: Copy>(v: &[X], i: usize) -> [X; 4] {
    std::array::from_fn(|j| v[i + j])
}
struct Ports<'a, X> {
    child: &'a [X],
    own: &'a [X],
    peer: &'a [X],
    witness: &'a [X],
}
struct Private(Vec<F>);
impl Drop for Private {
    fn drop(&mut self) {
        for v in &mut self.0 {
            v.0.zeroize();
        }
    }
}
pub(crate) struct Inputs {
    child: [Target; WIDTH],
    witness: Vec<Target>,
}

/// Reconstruct the issuer leaf independently of all public outputs. The
/// circuit recomputes this root with the same order and domains.
fn enrollment(o: &Opening) -> Digest {
    let owner = hash(OWNER, &[&o.secret.elements]);
    let mut node = hash(
        LEAF,
        &[
            &o.scope.elements,
            &[F::from_canonical_u32(o.slot)],
            &owner.elements,
            &o.key_id.elements,
            &limbs(o.allowance),
            &o.tree.elements,
        ],
    );
    for (i, sib) in o.path.iter().enumerate() {
        let (l, r) = if (o.slot >> i) & 1 == 0 {
            (node, *sib)
        } else {
            (*sib, node)
        };
        node = hash(NODE, &[&l.elements, &r.elements]);
    }
    node
}
fn statement(intent: &Intent) -> [F; WIDTH] {
    let s = &intent.statement;
    let mut out = [F::ZERO; WIDTH];
    out[..4].copy_from_slice(&s.root.elements);
    out[SLOT..HEAD].copy_from_slice(&[s.slot, s.seq, s.op].map(F::from_canonical_u32));
    for (row, hash) in out[HEAD..]
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip([s.head, s.tag, intent.event].iter().chain(&s.history))
    {
        *row = hash.elements;
    }
    out
}
fn prepare(
    o: &Opening,
    step: &Step,
    sig: &authorization::Signature,
    own: &[F],
    peer: &[F],
) -> Result<([F; WIDTH], Private)> {
    ensure!(
        own.len() == WIDTH && peer.len() == WIDTH,
        "monetary parent width"
    );
    let local = (step.op != BOOT)
        .then(|| Statement::parse(own))
        .transpose()?;
    let sent = (step.op == RECEIVE)
        .then(|| Statement::parse(peer))
        .transpose()?;
    let intent = Intent::new(enrollment(o), o, *step, local.as_ref(), sent.as_ref())?;
    let mut w = Private(Vec::with_capacity(PRIVATE));
    let out = &mut w.0;
    for d in [o.secret, o.key_id, o.scope] {
        out.extend(d.elements);
    }
    out.extend(limbs(o.allowance));
    for d in [o.tree, o.path[0], o.path[1]] {
        out.extend(d.elements);
    }
    out.push(F::from_canonical_u32(step.peer));
    out.extend(step.opening.elements);
    out.extend(step.nonce.elements);
    for v in [step.balance, step.amount, step.fee] {
        out.extend(limbs(v));
    }
    ensure!(out.len() == PAIRS);
    sig.append_monetary(out)?;
    ensure!(out.len() == ROUTES);
    for i in 0..COUNT {
        let used = |s: &Statement| s.history[i] != Digest::ZERO;
        let l = local.as_ref().is_some_and(used);
        let r = sent.as_ref().is_some_and(used);
        out.push(F::from_bool(l) - F::from_bool(r));
    }
    ensure!(out.len() == PRIVATE);
    Ok((statement(&intent), w))
}
impl Inputs {
    pub(crate) fn new(b: &mut B) -> Self {
        Self {
            child: b.add_virtual_target_arr(),
            witness: b.add_virtual_targets(PRIVATE),
        }
    }
    pub(crate) fn constrain(
        &self,
        b: &mut B,
        own: &[Target],
        peer: &[Target],
    ) -> (BoolTarget, BoolTarget) {
        let io = Ports {
            child: &self.child,
            own: &own[..WIDTH],
            peer: &peer[..WIDTH],
            witness: &self.witness,
        };
        let [active, receive] = kernel::transition(b, &io).map(BoolTarget::new_unsafe);
        b.register_public_inputs(&self.child);
        assert_eq!(b.num_public_inputs(), WIDTH);
        (active, receive)
    }
    pub(crate) fn set(
        &self,
        pw: &mut PartialWitness<F>,
        o: &Opening,
        step: &Step,
        sig: &authorization::Signature,
        own: &[F],
        peer: &[F],
    ) -> Result<()> {
        let (child, w) = prepare(o, step, sig, own, peer)?;
        let port = Ports {
            child: &child,
            own,
            peer,
            witness: &w.0,
        };
        reduce::audit(&port)?;
        let after = match step.op {
            SEND => step
                .balance
                .checked_sub(step.amount)
                .and_then(|x| x.checked_sub(step.fee)),
            REDEEM => step.balance.checked_sub(step.amount),
            _ => step.balance.checked_add(step.amount),
        }
        .ok_or_else(|| anyhow::anyhow!("money range"))?;
        direct_lattice::audit(step.op, step.balance, step.amount, step.fee, after)?;
        pw.set_target_arr(&self.child, &child)?;
        pw.set_target_arr(&self.witness, &w.0)?;
        eprintln!(
            "money_transition=checked op={} parents={}+{} lattice_bytes=512 proof_backend=fri",
            step.op,
            u8::from(step.op != BOOT),
            u8::from(step.op == RECEIVE)
        );
        Ok(())
    }
}
