//! Stage A2, step 7: the full Receive pair in the uniform layout.
//!
//! - `Wiring`: a circuit under construction (arrays at absolute indices,
//!   families, tables, the copy argument). An export can be reserved before
//!   its array exists, so blocks may read each other in either order.
//! - The permutation pool: every RP57 permutation of a circuit in one family.
//!   The input array gains the generic input cells (absorbed a, b; a Merkle
//!   node's bit, sibling and swap; the predecessor's unused lanes) and four
//!   rows: `s = bit (sib - in0 + s)`, bit boolean, and at nodes (a constant
//!   selector column) `in1 = sib - s`, `in2 = node domain`. The outputs are
//!   one export; each permutation reads, where it applies (mask columns):
//!   chain `(in0 - a, in1 - b, in2)` from a 3-tuple entry (the previous
//!   output, a start state, a leaf input), lane 0 `a` and lane 1 `b` from
//!   one-value entries (absorbed words, or zero), node `(in0 - s, j1, j2)`
//!   from its predecessor's output.
//! - The own relation (Receive), as stage A's `receive_relation`: the
//!   statement sponge (102 permutations, two values absorbed each), two
//!   indexed-tree insertions (6 leaf hashes, 4 Merkle paths of 32 nodes,
//!   r1 = r1b), two signed messages (sponge digests, SHA-256, the comb), 4
//!   comparisons, 10 u128 checks, 5 byte encodings and 1,000 logic triples.

use std::collections::HashMap;

use ff::{Field, PrimeField};
use iroha_pasta::poseidon::{PoseidonField, permute};
use num_bigint::BigUint;

use crate::fs::{Scalar, SpikeRng};
use crate::nonnative::{
    self, Comb, chunk_values, chunk_widths, fp_u, pow2, range_lookups, recompose,
};
use crate::p256;
use crate::sha::{self, Sha};
#[path = "archive_receiver_projection.rs"]
pub(crate) mod archive_receiver_projection;
#[cfg(test)]
#[path = "backend_chain_tests.rs"]
pub(crate) mod backend_chain_tests;
#[cfg(test)]
#[path = "io_binding_tests.rs"]
mod io_binding_tests;
use crate::uniform::{
    self, Array, ChallengeRows, Copies, Export, Import, Lin, RP_FULL, RP_INPUT, constant, link,
    own, plus, scaled,
};

pub type Fp = iroha_pasta::Fp;
pub type Fq = crate::verifier::Fq;

// ---------------------------------------------------------------- wiring

/// A circuit under construction.
pub struct Wiring<F> {
    /// Explicit independently randomizable product gates for ZK evaluations.
    pub product_masks: Vec<(usize, [usize; 3])>,
    pub arrays: Vec<Array<F>>,
    pub pi: Vec<usize>,
    pub counts: Vec<usize>,
    pub tables: Vec<(usize, u32)>,
    exports: Vec<Option<Export<F>>>,
    imports: Vec<Import<F>>,
    /// Second-phase rows over the LogUp challenges.
    pub challenge: ChallengeRows<F>,
    /// Arrays in z's public half and the late io (see `Copies`).
    pub io_arrays: Vec<(usize, usize)>,
    pub late_io: Vec<(usize, usize, usize, usize)>,
    /// The link phase (see `Copies`).
    pub link: crate::uniform::LinkPhase<F>,
    /// The wallet row (see `Copies`).
    pub wallet: Option<(usize, usize)>,
    /// A sealed wiring's packed templates ([`Wiring::sealed`]): the rows and
    /// lookups of the arrays swept so far, and how many arrays that is.
    templates: Option<uniform::PackedTemplates<F>>,
    swept: usize,
}

impl<F: Scalar> Default for Wiring<F> {
    fn default() -> Self {
        Wiring {
            product_masks: Vec::new(),
            arrays: Vec::new(),
            pi: Vec::new(),
            counts: Vec::new(),
            tables: Vec::new(),
            exports: Vec::new(),
            imports: Vec::new(),
            challenge: ChallengeRows::default(),
            io_arrays: Vec::new(),
            late_io: Vec::new(),
            link: crate::uniform::LinkPhase::default(),
            wallet: None,
            templates: None,
            swept: 0,
        }
    }
}

impl<F: Scalar> Wiring<F> {
    /// A wiring that seals its arrays' templates as it grows: a native
    /// operation's, which is only built packed and proved.
    ///
    /// An array's rows and lookup tuples are moved into the wiring's packed
    /// store ([`uniform::PackedTemplates`]: eight or sixteen bytes per term, equal
    /// coefficient vectors and equal link maps stored once) when the wiring
    /// next grows, so the builder's form of a row lives from its gadget to
    /// the next one and no longer to the build. A sealed array's `rows` and
    /// `lookups` are empty. A gadget may still push onto them: what it
    /// pushes is sealed after what the array holds, in order. It must not
    /// read them, nor take an array back out except through
    /// [`Wiring::pop`]. [`Wiring::finish`] gives every array its templates
    /// back in the builder's form; [`Wiring::finish_sealed`] hands the
    /// packed store to the build.
    pub(crate) fn sealed() -> Self {
        // (A test can have every wiring keep the builder's form.)
        #[cfg(test)]
        if uniform::test_build::builder_form() {
            return Self::default();
        }
        Wiring {
            templates: Some(uniform::PackedTemplates::default()),
            ..Self::default()
        }
    }

    /// Seals the arrays added since the last sweep (through
    /// [`Wiring::push`] or straight onto `arrays`), and what gadgets have
    /// pushed since onto arrays sealed earlier. Every call that adds to the
    /// wiring sweeps.
    fn sweep(&mut self) {
        let Some(templates) = &mut self.templates else {
            return;
        };
        let n = self.arrays.len();
        if self.swept > n {
            templates.truncate(n);
            self.swept = n;
        }
        // (Rows pushed onto an array sealed earlier wait in the builder's
        // form at most until the wiring is 64 arrays longer.)
        let from = if n / 64 != self.swept / 64 {
            0
        } else {
            self.swept
        };
        for a in from..n {
            templates.seal(a, &mut self.arrays[a]);
        }
        self.swept = n;
    }
    /// Takes the last array back out, its templates in the builder's form.
    pub fn pop(&mut self) -> Option<Array<F>> {
        let mut array = self.arrays.pop()?;
        let a = self.arrays.len();
        if let Some(templates) = &mut self.templates {
            templates.unseal(a, &mut array);
            templates.truncate(a);
            self.swept = self.swept.min(a);
        }
        Some(array)
    }
    pub fn family(&mut self, pi: usize, count: usize) -> usize {
        self.sweep();
        self.pi.push(pi);
        self.counts.push(count);
        self.pi.len() - 1
    }
    /// Adds `arr` and sweeps ([`Wiring::sweep`]).
    pub fn push(&mut self, arr: Array<F>) -> usize {
        self.arrays.push(arr);
        self.sweep();
        self.arrays.len() - 1
    }
    pub fn reserve(&mut self) -> usize {
        self.sweep();
        self.exports.push(None);
        self.exports.len() - 1
    }
    pub fn set_export(&mut self, e: usize, array: usize, tuple: Vec<Lin<F>>) {
        assert!(self.exports[e].is_none(), "export {e} set once");
        self.exports[e] = Some(Export { array, tuple });
    }
    pub fn export(&mut self, array: usize, tuple: Vec<Lin<F>>) -> usize {
        let e = self.reserve();
        self.set_export(e, array, tuple);
        e
    }
    /// A read site; skipped when nothing reads.
    pub fn import(&mut self, array: usize, tuple: Vec<Lin<F>>, from: Vec<Option<(usize, usize)>>) {
        self.sweep();
        if from.iter().any(|f| f.is_some()) {
            self.imports.push(Import { array, tuple, from });
        }
    }
    /// Slots of array `a` (its family's p range times 2^rho).
    pub fn slots(&self, a: usize) -> usize {
        1usize << (self.pi[self.arrays[a].family] + self.arrays[a].rho)
    }
    pub fn copy_sites(&self) -> (usize, usize) {
        (self.exports.len(), self.imports.len())
    }
    /// The wiring's parts for a build from the builder's form: a sealed
    /// wiring's arrays get their templates back first.
    pub fn finish(
        mut self,
    ) -> (
        Vec<Array<F>>,
        Vec<usize>,
        Vec<usize>,
        Vec<(usize, u32)>,
        Copies<F>,
    ) {
        if let Some(mut templates) = self.templates.take() {
            for (a, array) in self.arrays.iter_mut().enumerate() {
                templates.unseal(a, array);
            }
        }
        let (arrays, _, pi, counts, tables, copies) = self.finish_sealed();
        (arrays, pi, counts, tables, copies)
    }

    /// The wiring's parts for a packed build: its arrays, and the packed
    /// templates of a sealed wiring (everything pushed since the last sweep
    /// sealed first; empty for a wiring that kept the builder's form, whose
    /// arrays the build packs itself).
    #[allow(clippy::type_complexity)]
    pub(crate) fn finish_sealed(
        mut self,
    ) -> (
        Vec<Array<F>>,
        uniform::PackedTemplates<F>,
        Vec<usize>,
        Vec<usize>,
        Vec<(usize, u32)>,
        Copies<F>,
    ) {
        let templates = match self.templates.take() {
            Some(mut templates) => {
                templates.truncate(self.arrays.len());
                for (a, array) in self.arrays.iter_mut().enumerate() {
                    templates.seal(a, array);
                }
                templates
            }
            None => uniform::PackedTemplates::default(),
        };
        let exports = self
            .exports
            .into_iter()
            .enumerate()
            .map(|(e, x)| x.unwrap_or_else(|| panic!("export {e} set")))
            .collect();
        (
            self.arrays,
            templates,
            self.pi,
            self.counts,
            self.tables,
            Copies {
                exports,
                product_masks: self.product_masks,
                imports: self.imports,
                challenge: self.challenge,
                io_arrays: self.io_arrays,
                late_io: self.late_io,
                link: self.link,
                wallet: self.wallet,
            },
        )
    }
}

/// A global array of constants only: no cells, one export of `tuples` (one
/// instance each).
pub fn constant_entries<F: Scalar>(
    w: &mut Wiring<F>,
    gfam: usize,
    name: &'static str,
    tuples: &[Vec<F>],
) -> usize {
    let n = tuples.len();
    let rho = n.next_power_of_two().trailing_zeros() as usize;
    let a = w.push(Array {
        name,
        family: gfam,
        rho,
        r_count: n,
        fixed: false,
        lookups: Vec::new(),
        widths: Vec::new(),
        rows: Vec::new(),
        values: Vec::new(),
    });
    let width = tuples[0].len();
    let tuple = (0..width)
        .map(|k| {
            constant(
                (0..1usize << rho)
                    .map(|r| tuples.get(r).map_or(F::ZERO, |t| t[k]))
                    .collect(),
            )
        })
        .collect();
    w.export(a, tuple)
}

// ------------------------------------------------------ permutation pool

/// A 3-tuple entry a permutation reads: a pool output, or another export's
/// entry (start states, leaf inputs).
#[derive(Clone, Copy, Debug)]
pub enum Src3 {
    Out(usize),
    Entry(usize, usize),
}

struct Spec<F> {
    input: [F; 3],
    chain: Option<Src3>,
    lanes: [Option<(usize, usize)>; 2],
    node: Option<Src3>,
    /// a, b, bit, sib, s, j1, j2.
    cells: [F; 7],
}

/// Input array cells after the three lanes.
pub const P_A: usize = 3;
pub const P_B: usize = 4;
pub const P_BIT: usize = 5;
pub const P_SIB: usize = 6;
pub const P_S: usize = 7;
pub const P_J1: usize = 8;
pub const P_J2: usize = 9;

pub struct Pool<F> {
    specs: Vec<Spec<F>>,
    outputs: Vec<[F; 3]>,
    domain: F,
}

/// Where the pool's arrays sit.
#[derive(Clone, Copy, Debug)]
pub struct PoolIdx {
    pub input: usize,
    pub perms: usize,
}

impl<F: Scalar + PoseidonField> Pool<F> {
    pub fn new(domain: F) -> Self {
        Pool {
            specs: Vec::new(),
            outputs: Vec::new(),
            domain,
        }
    }
    fn run(
        &mut self,
        input: [F; 3],
        chain: Option<Src3>,
        lanes: [Option<(usize, usize)>; 2],
        node: Option<Src3>,
        cells: [F; 7],
    ) -> usize {
        let mut st = input;
        permute(&mut st);
        self.specs.push(Spec {
            input,
            chain,
            lanes,
            node,
            cells,
        });
        self.outputs.push(st);
        self.outputs.len() - 1
    }
    /// input = src + (a, b, 0); each absorbed lane free (`None`) or read from
    /// a one-value entry.
    pub fn chain(
        &mut self,
        src: Src3,
        src_val: [F; 3],
        ab: [F; 2],
        lanes: [Option<(usize, usize)>; 2],
    ) -> usize {
        let input = [src_val[0] + ab[0], src_val[1] + ab[1], src_val[2]];
        self.run(
            input,
            Some(src),
            lanes,
            None,
            [ab[0], ab[1], F::ZERO, F::ZERO, F::ZERO, F::ZERO, F::ZERO],
        )
    }
    /// A Merkle node: (cur + s, sib - s, domain), cur the predecessor's lane
    /// 0 and s = bit (sib - cur).
    pub fn node(&mut self, prev: Src3, prev_val: [F; 3], bit: bool, sib: F) -> usize {
        let cur = prev_val[0];
        let s = if bit { sib - cur } else { F::ZERO };
        let input = [cur + s, sib - s, self.domain];
        self.run(
            input,
            None,
            [None, None],
            Some(prev),
            [
                F::ZERO,
                F::ZERO,
                F::from(bit as u64),
                sib,
                s,
                prev_val[1],
                prev_val[2],
            ],
        )
    }
    pub fn out(&self, p: usize) -> [F; 3] {
        self.outputs[p]
    }
    pub fn len(&self) -> usize {
        self.outputs.len()
    }

    /// Builds the RP57 arrays and the node selector column into `w`, sets the
    /// outputs' export `e_out` and adds the reads.
    pub fn build(self, w: &mut Wiring<F>, e_out: usize, rng: &mut SpikeRng) -> PoolIdx {
        let n = self.specs.len();
        let log = n.next_power_of_two().trailing_zeros() as usize;
        let inputs: Vec<[F; 3]> = self.specs.iter().map(|s| s.input).collect();
        let (mut arrays, pis, outs) = uniform::rp57_with(log, &inputs, rng);
        assert!(outs == self.outputs, "pool outputs");
        let (at, fam) = (w.arrays.len(), w.pi.len());
        uniform::relocate(&mut arrays, at, fam);
        w.product_masks.push((at + uniform::RP_MASK, [0, 1, 2]));
        w.pi.extend([pis[0], pis[1]]);
        w.counts.extend([n, 2]);
        let slots = 1usize << log;
        let kap = at + arrays.len();
        {
            let input = &mut arrays[RP_INPUT];
            let mut extra = vec![vec![F::ZERO; slots]; 7];
            for (p, s) in self.specs.iter().enumerate() {
                for (k, v) in s.cells.iter().enumerate() {
                    extra[k][p] = *v;
                }
            }
            input.values.extend(extra);
            input.widths.extend([255, 255, 1, 255, 255, 255, 255]);
            let o = |k: usize| own::<F>(k, 1);
            let neg = |l: Lin<F>| scaled(&l, -F::ONE);
            let kl = link::<F>(kap, 0, vec![Some(0)], F::ONE);
            input.rows.push([
                o(P_BIT),
                plus(&plus(&o(P_SIB), &o(P_S)), &neg(o(0))),
                o(P_S),
            ]);
            input.rows.push([o(P_BIT), o(P_BIT), o(P_BIT)]);
            input.rows.push([
                kl.clone(),
                plus(&plus(&o(1), &neg(o(P_SIB))), &o(P_S)),
                Vec::new(),
            ]);
            input
                .rows
                .push([kl, plus(&o(2), &constant(vec![-self.domain])), Vec::new()]);
        }
        let kappa: Vec<F> = (0..slots)
            .map(|p| {
                if self.specs.get(p).is_some_and(|s| s.node.is_some()) {
                    F::ONE
                } else {
                    F::ZERO
                }
            })
            .collect();
        w.arrays.extend(arrays);
        let kap2 = w.push(Array {
            name: "pool node selector",
            family: fam,
            rho: 0,
            r_count: 1,
            fixed: true,
            lookups: Vec::new(),
            widths: vec![1],
            rows: Vec::new(),
            values: vec![kappa],
        });
        assert_eq!(kap, kap2);
        let mds = F::rp57().mds();
        let lane = |k: usize| -> Lin<F> {
            (0..3).fold(Vec::new(), |acc, j| {
                plus(
                    &acc,
                    &link(at + RP_FULL, 3 * j + 2, vec![Some(7)], mds[k][j]),
                )
            })
        };
        let ip = at + RP_INPUT;
        w.set_export(e_out, ip, vec![lane(0), lane(1), lane(2)]);
        let resolve = |s: Src3| match s {
            Src3::Out(q) => (e_out, q),
            Src3::Entry(e, i) => (e, i),
        };
        let from = |f: &dyn Fn(&Spec<F>) -> Option<(usize, usize)>| -> Vec<Option<(usize, usize)>> {
            (0..slots).map(|p| self.specs.get(p).and_then(f)).collect()
        };
        let o = |k: usize| own::<F>(k, 1);
        let neg = |l: Lin<F>| scaled(&l, -F::ONE);
        w.import(
            ip,
            vec![plus(&o(0), &neg(o(P_A))), plus(&o(1), &neg(o(P_B))), o(2)],
            from(&|s| s.chain.map(resolve)),
        );
        w.import(ip, vec![o(P_A)], from(&|s| s.lanes[0]));
        w.import(ip, vec![o(P_B)], from(&|s| s.lanes[1]));
        w.import(
            ip,
            vec![plus(&o(0), &neg(o(P_S))), o(P_J1), o(P_J2)],
            from(&|s| s.node.map(resolve)),
        );
        PoolIdx {
            input: ip,
            perms: n,
        }
    }
}

// ---------------------------------------------------------- own relation

pub const NODE_DOMAIN: u64 = 0x6b67_7769_6d6e_6431;
pub const LEAF_DOMAIN: u64 = 0x6b67_7769_6d6c_6631;
pub const DEPTH: usize = 32;
/// Receive's statement sponge: permutations, as stage A (`operations()`).
pub const STATEMENT_PERMS: usize = 102;

/// A wallet's payment key: its secret scalar (the experiment signs with it;
/// a phone's never leaves its secure hardware) and its point.
#[derive(Clone, Debug)]
pub struct WalletKey {
    pub d: BigUint,
    pub q: p256::Point,
}

impl WalletKey {
    /// The key labelled `label`, a deterministic stand-in for a hardware key.
    pub fn labelled(label: &str) -> Self {
        let n = p256::n();
        let d = p256::scalar_below(label, &n);
        let q = p256::mul(&p256::generator(), &d).expect("a key");
        WalletKey { d, q }
    }
    /// The experiment's usual key (the comb's since stage A).
    pub fn stand_in() -> Self {
        Self::labelled("receiver-d")
    }
}

/// The io index of a P circuit's table commitment, the wallet's state: the
/// commitment to its key's comb tables as its wallet row holds them, four
/// 128-bit limbs (x low, x high, y low, y high).
pub const TABLE_IO: usize = 56;

/// Public P io for the research head: the own relation's final signed
/// statement-sponge digest. TODO: replace the synthetic statement with the
/// canonical monetary state encoding before production integration.
pub const HEAD_IO: usize = 4;
/// Exact statement digest exposed by every completed monetary operation.
pub const STATEMENT_IO: usize = 5;
/// Exact signed receipt object digest exposed by every completed operation.
pub const RECEIPT_IO: usize = 6;

/// Authenticated leaves opened by the recursive verifier for wallet slot zero.
/// Only this module may construct the production value, after assembling the
/// scalar/point verifiers, their cross-field binding and deferred claim owner.
/// A caller cannot turn an arbitrary witness array into predecessor authority.
#[derive(Clone)]
pub struct VerifiedPredecessor {
    io: usize,
    leaves: usize,
}

impl VerifiedPredecessor {
    fn from_verified_slot(w: &Wiring<Fp>, io: usize) -> Self {
        let a = &w.arrays[io];
        assert_eq!(a.cells(), 1, "one verified IO-fold cell");
        assert!(a.rho >= 7, "complete monetary public profile");
        let leaves = (1usize << a.rho) / 2;
        assert!(
            leaves + KIND_IO + 2 <= a.r_count,
            "all profile leaves present"
        );
        Self { io, leaves }
    }

    fn at(&self, index: usize) -> crate::send_arithmetic::Source {
        crate::send_arithmetic::Source {
            array: self.io,
            cell: 0,
            instance: self.leaves + index,
        }
    }

    pub fn head(&self) -> crate::send_arithmetic::Source {
        self.at(HEAD_IO)
    }
    pub fn context(&self) -> [crate::send_arithmetic::Source; crate::bootstrap_context::FIELDS] {
        std::array::from_fn(|i| self.at(crate::bootstrap_context::CONTEXT_IO + i))
    }
    pub fn lineage(
        &self,
    ) -> [crate::send_arithmetic::Source; crate::bootstrap_context::LINEAGE_FIELDS] {
        std::array::from_fn(|i| self.at(crate::bootstrap_context::LINEAGE_IO + i))
    }
    pub fn table(&self) -> [crate::send_arithmetic::Source; 4] {
        std::array::from_fn(|i| self.at(TABLE_IO + i))
    }

    /// Synthetic verifier leaves for component tests only. Tests must bind
    /// these leaves to their public context when testing authority changes.
    /// Production builds have no constructor outside this verifier module.
    #[cfg(test)]
    pub(crate) fn fixture(w: &mut Wiring<Fp>, family: usize, values: [Fp; 64]) -> Self {
        let mut leaves = vec![Fp::ZERO; 128];
        leaves[64..].copy_from_slice(&values);
        let io = w.push(Array {
            name: "test verified predecessor leaves",
            family,
            rho: 7,
            r_count: 128,
            fixed: false,
            lookups: vec![],
            widths: vec![255],
            rows: vec![],
            values: vec![leaves],
        });
        Self::from_verified_slot(w, io)
    }
}

/// Candidate incoming Send fields and the total verifier's derived verdict.
/// Candidate fields do not confer predecessor authority when the verdict is
/// false. Production construction belongs exclusively to this verifier owner.
pub struct IncomingProofFacts {
    io: usize,
    leaves: usize,
    validity: crate::send_arithmetic::Source,
    proof_digest: crate::send_arithmetic::Source,
}

pub(crate) fn native_predecessor(
    w: &mut Wiring<Fp>,
    family: usize,
    head: &crate::native::VerifiedWalletHead,
) -> VerifiedPredecessor {
    let io = native_profile(w, family, head.profile());
    VerifiedPredecessor::from_verified_slot(w, io)
}

fn native_profile(w: &mut Wiring<Fp>, family: usize, profile: &[Fp; 64]) -> usize {
    let mut values = vec![Fp::ZERO; 128];
    values[64..].copy_from_slice(profile);
    w.push(Array {
        name: "sealed native verified profile",
        family,
        rho: 7,
        r_count: 128,
        fixed: false,
        lookups: Vec::new(),
        widths: vec![255],
        rows: vec![[
            plus(
                &own(0, 128),
                &constant(values.iter().map(|v| -*v).collect()),
            ),
            constant(vec![Fp::ONE; 128]),
            Vec::new(),
        ]],
        values: vec![values],
    })
}

pub(crate) fn native_incoming_candidate(
    w: &mut Wiring<Fp>,
    family: usize,
    payment: &crate::native::IncomingCandidate,
) -> IncomingProofFacts {
    let io = native_profile(w, family, payment.profile());
    let digest = payment.proof_digest();
    let validity = Fp::from(u64::from(payment.valid()));
    let array = w.push(Array {
        name: "sealed native verified proof facts",
        family,
        rho: 0,
        r_count: 1,
        fixed: false,
        lookups: Vec::new(),
        widths: vec![1, 255],
        rows: vec![
            [
                plus(&own(0, 1), &constant(vec![-validity])),
                constant(vec![Fp::ONE]),
                Vec::new(),
            ],
            [
                plus(&own(1, 1), &constant(vec![-digest])),
                constant(vec![Fp::ONE]),
                Vec::new(),
            ],
        ],
        values: vec![vec![validity], vec![digest]],
    });
    IncomingProofFacts {
        io,
        leaves: 64,
        validity: crate::send_arithmetic::Source {
            array,
            cell: 0,
            instance: 0,
        },
        proof_digest: crate::send_arithmetic::Source {
            array,
            cell: 1,
            instance: 0,
        },
    }
}

impl IncomingProofFacts {
    fn at(&self, index: usize) -> crate::send_arithmetic::Source {
        crate::send_arithmetic::Source {
            array: self.io,
            cell: 0,
            instance: self.leaves + index,
        }
    }
    pub fn head(&self) -> crate::send_arithmetic::Source {
        self.at(HEAD_IO)
    }
    pub fn statement_digest(&self) -> crate::send_arithmetic::Source {
        self.at(STATEMENT_IO)
    }
    pub fn receipt_digest(&self) -> crate::send_arithmetic::Source {
        self.at(RECEIPT_IO)
    }
    pub fn context(&self) -> [crate::send_arithmetic::Source; crate::bootstrap_context::FIELDS] {
        std::array::from_fn(|i| self.at(crate::bootstrap_context::CONTEXT_IO + i))
    }
    pub fn lineage(
        &self,
    ) -> [crate::send_arithmetic::Source; crate::bootstrap_context::LINEAGE_FIELDS] {
        std::array::from_fn(|i| self.at(crate::bootstrap_context::LINEAGE_IO + i))
    }
    pub fn table(&self) -> [crate::send_arithmetic::Source; 4] {
        std::array::from_fn(|i| self.at(TABLE_IO + i))
    }
    pub fn kind(&self) -> [crate::send_arithmetic::Source; 2] {
        std::array::from_fn(|i| self.at(KIND_IO + i))
    }
    pub fn validity(&self) -> crate::send_arithmetic::Source {
        self.validity
    }
    pub fn proof_digest(&self) -> crate::send_arithmetic::Source {
        self.proof_digest
    }

    /// Isolated test ports, requiring explicit public joins in each harness.
    #[cfg(test)]
    pub(crate) fn fixture(
        w: &mut Wiring<Fp>,
        family: usize,
        values: [Fp; 64],
        validity: Fp,
        proof_digest: Fp,
    ) -> Self {
        let p = VerifiedPredecessor::fixture(w, family, values);
        let facts = w.push(Array {
            name: "test incoming proof verdict and digest",
            family,
            rho: 0,
            r_count: 1,
            fixed: false,
            lookups: vec![],
            widths: vec![1, 255],
            rows: vec![],
            values: vec![vec![validity], vec![proof_digest]],
        });
        Self {
            io: p.io,
            leaves: p.leaves,
            validity: crate::send_arithmetic::Source {
                array: facts,
                cell: 0,
                instance: 0,
            },
            proof_digest: crate::send_arithmetic::Source {
                array: facts,
                cell: 1,
                instance: 0,
            },
        }
    }
}

/// The own relation's predecessor and exposed successor head.
pub struct HeadIdx {
    /// Private context: predecessor head at row 0, operation kind at row 1.
    pub context: usize,
}

/// The signed context of a research transition. Bootstrap has no
/// predecessor and pins that value to zero; other kinds bind it to their
/// verified predecessor below. The operation kind is always constrained.
fn head_context(w: &mut Wiring<Fp>, gfam: usize, op: &Op, predecessor: Fp) -> (usize, usize) {
    let one = Fp::ONE;
    let kind = Fp::from(op.kind as u64);
    let mut rows = vec![[
        plus(&own(0, 2), &constant(vec![Fp::ZERO, -kind])),
        constant(vec![Fp::ZERO, one]),
        Vec::new(),
    ]];
    if op.kind == BOOTSTRAP {
        rows.push([own(0, 2), constant(vec![one, Fp::ZERO]), Vec::new()]);
    }
    let a = w.push(Array {
        name: "head predecessor and kind",
        family: gfam,
        rho: 1,
        r_count: 2,
        fixed: false,
        lookups: Vec::new(),
        widths: vec![255],
        rows,
        values: vec![vec![predecessor, kind]],
    });
    let e = w.export(a, vec![own(0, 2)]);
    (a, e)
}

/// Exposes exactly lane 0 of the signed statement's final permutation.
/// The other two lanes are private witnesses in the copy opening.
fn head_output(
    w: &mut Wiring<Fp>,
    gfam: usize,
    e_out: usize,
    last: usize,
    value: [Fp; 3],
) -> usize {
    let head = w.push(Array {
        name: "head io",
        family: gfam,
        rho: 0,
        r_count: 1,
        fixed: false,
        lookups: Vec::new(),
        widths: vec![255],
        rows: Vec::new(),
        values: vec![vec![value[0]]],
    });
    w.io_arrays.push((head, HEAD_IO));
    let opening = w.push(Array {
        name: "head sponge opening",
        family: gfam,
        rho: 0,
        r_count: 1,
        fixed: false,
        lookups: Vec::new(),
        widths: vec![255; 3],
        rows: vec![[
            plus(&own(0, 1), &link(head, 0, vec![Some(0)], -Fp::ONE)),
            constant(vec![Fp::ONE]),
            Vec::new(),
        ]],
        values: value.into_iter().map(|v| vec![v]).collect(),
    });
    w.import(
        opening,
        vec![own(0, 1), own(1, 1), own(2, 1)],
        vec![Some((e_out, last))],
    );
    head
}

/// The own statement must consume the head of proof 0, the wallet's
/// predecessor, never the counterparty's proof. `io` is the authenticated
/// io-fold array from that proof's scalar verifier.
fn predecessor_head_tie(w: &mut Wiring<Fp>, host: usize, context: usize, io: usize) {
    let leaves = (1usize << w.arrays[io].rho) / 2;
    let row = plus(
        &link(context, 0, vec![Some(0)], Fp::ONE),
        &link(io, 0, vec![Some(leaves + HEAD_IO)], -Fp::ONE),
    );
    w.arrays[host]
        .rows
        .push([row, constant(vec![Fp::ONE]), Vec::new()]);
}

/// The issuer's computation at enrollment, which the credential certifies:
/// the commitment to a key's comb tables as a P circuit's wallet row holds
/// them (unblinded; cell `k` of table row `i` at column `512 k + i`), on the
/// P side's generators. Every P proof of the wallet commits to it.
pub fn wallet_table_commitment(
    q: &p256::Point,
    gens: &crate::ipa::Gens<iroha_pasta::Eq>,
) -> crate::ipa::Aff<iroha_pasta::Eq> {
    let n = nonnative::WALLET_ROWS;
    let vals = nonnative::wallet_table_values(q);
    let mut row = vec![Fp::ZERO; vals.len() * n];
    for (k, col) in vals.iter().enumerate() {
        row[k * n..(k + 1) * n].copy_from_slice(col);
    }
    crate::spartan::commit_public::<iroha_pasta::Eq>(gens, &row)
}

/// A P circuit's table commitment as public io (`TABLE_IO`): an io array of
/// its four limbs. Returns (the array, the limbs).
fn table_io(
    w: &mut Wiring<Fp>,
    gfam: usize,
    c_table: &crate::ipa::Aff<iroha_pasta::Eq>,
) -> (usize, [Fp; 4]) {
    let limbs = crate::spartan::limbs_of_point::<iroha_pasta::Eq>(c_table);
    let io = w.push(Array {
        name: "table commitment io",
        family: gfam,
        rho: 2,
        r_count: 4,
        fixed: false,
        lookups: Vec::new(),
        widths: vec![128],
        rows: Vec::new(),
        values: vec![limbs.to_vec()],
    });
    w.io_arrays.push((io, TABLE_IO));
    (io, limbs)
}

/// An operation's own relation, by its census counts (`operation::operations`):
/// the statement sponge's permutations, the indexed-tree insertions, the
/// signatures under the payment key (each over a statement digest, SHA-256
/// and the comb), and the small blocks.
#[derive(Clone, Copy, Debug)]
pub struct Op {
    pub label: &'static str,
    /// The circuit kind its proofs carry in their io (`KIND_IO`).
    pub kind: usize,
    pub statement_perms: usize,
    pub insertions: usize,
    pub signatures: usize,
    pub comparisons: usize,
    pub u128s: usize,
    pub bytes: usize,
    /// Logic triples (a, b boolean, ab = a b): three rows each.
    pub logic: usize,
}

impl Op {
    /// Receive (proposal §3.2): the census's `common + 4 + 4` permutations,
    /// the consumed-credit and credit-digest insertions, tau_recv and the
    /// receiver's Request signature, 4 comparisons, 10 u128 values, 5 byte
    /// encodings (the Payment digest's elements), 3,000 logic rows.
    pub const RECEIVE: Op = Op {
        label: "Receive",
        kind: RECEIVE,
        statement_perms: STATEMENT_PERMS,
        insertions: 2,
        signatures: 2,
        comparisons: 4,
        u128s: 10,
        bytes: 5,
        logic: 1000,
    };
    /// Send (proposal §3.1): `common + 20 + 5` permutations (the rest-digest
    /// opening for the fee policy and the fee schedule object), the
    /// pending-outgoing descriptor's insertion, tau_send under the payment
    /// key, 2 comparisons, 12 u128 values, no byte encodings, 2,000 logic
    /// rows.
    pub const SEND: Op = Op {
        label: "Send",
        kind: SEND,
        statement_perms: 94 + 20 + 5,
        insertions: 1,
        signatures: 1,
        comparisons: 2,
        u128s: 12,
        bytes: 0,
        logic: 667,
    };
    /// Bootstrap (proposal §3.2; Λ/Ω §2.6): the chain's first link. It
    /// builds the unique zero state (no predecessor; empty maps and chains,
    /// so no insertion) and checks, at the start of the chain, the three
    /// signatures its leaf verifies: its own receipt under the payment key,
    /// the current credential (issuer key) and the scheme-root certificate
    /// (root key). All three use the comb here, a stand-in: the issuer's and
    /// the root's keys need tables of their own. Statement sponge: the
    /// successor head (17), the statement digest (10), the operation id (3),
    /// the receipt message (6), the credential opening (12) and the
    /// credential's and certificate's messages (8 + 8): 64 permutations. 2
    /// comparisons, 4 u128 values (zero balance, burned total, ordinals), no
    /// byte encodings, about 1,000 logic rows. Not in it: the wallet's comb
    /// tables from its key (one time, `operation::bootstrap_cost`, about
    /// 253k constraints at m = 16), which no uniform gadget builds yet.
    #[cfg(test)]
    pub const BOOTSTRAP: Op = Op {
        label: "Bootstrap",
        kind: BOOTSTRAP,
        statement_perms: 64,
        insertions: 0,
        signatures: 3,
        comparisons: 2,
        u128s: 4,
        bytes: 0,
        logic: 334,
    };
}

/// The smallest `rho` with `count <= 2^rho` (at least one variable).
fn rho_for(count: usize) -> usize {
    (count.max(2).next_power_of_two().trailing_zeros() as usize).max(1)
}

fn lane0(a: Fp, b: Fp, c: Fp) -> Fp {
    let mut st = [a, b, c];
    permute(&mut st);
    st[0]
}

/// A sparse Merkle tree (native, for consistent openings), as stage A.
struct Smt {
    depth: usize,
    nodes: HashMap<(usize, u64), Fp>,
    empty: Vec<Fp>,
}

impl Smt {
    fn new(depth: usize) -> Self {
        let mut empty = vec![Fp::ZERO];
        for l in 0..depth {
            let e = empty[l];
            empty.push(lane0(e, e, Fp::from(NODE_DOMAIN)));
        }
        Smt {
            depth,
            nodes: HashMap::new(),
            empty,
        }
    }
    fn get(&self, level: usize, idx: u64) -> Fp {
        self.nodes
            .get(&(level, idx))
            .copied()
            .unwrap_or(self.empty[level])
    }
    fn set_leaf(&mut self, mut idx: u64, leaf: Fp) {
        self.nodes.insert((0, idx), leaf);
        for l in 0..self.depth {
            let (left, right) = (self.get(l, idx & !1), self.get(l, idx | 1));
            idx >>= 1;
            self.nodes
                .insert((l + 1, idx), lane0(left, right, Fp::from(NODE_DOMAIN)));
        }
    }
    fn path(&self, idx: u64) -> Vec<Fp> {
        (0..self.depth)
            .map(|l| self.get(l, (idx >> l) ^ 1))
            .collect()
    }
    fn root(&self) -> Fp {
        self.get(self.depth, 0)
    }
}

fn leaf(k: Fp, v: Fp, n: Fp) -> Fp {
    lane0(k, v, n + Fp::from(LEAF_DOMAIN))
}

/// Indices of the own relation's parts (tests and the full pair).
pub struct OwnIdx {
    pub pool: PoolIdx,
    pub statement: Vec<usize>,
    /// The insertions' arrays (none without insertions).
    #[cfg(test)]
    pub insertion_values: Option<usize>,
    #[cfg(test)]
    pub roots: Option<usize>,
    pub comb: usize,
    #[cfg(test)]
    pub comparisons: usize,
    /// The byte encodings (none in Send).
    #[cfg(test)]
    pub bytes: Option<usize>,
    /// Present in the recursive Send, Receive and Bootstrap relations.
    pub head: Option<HeadIdx>,
}

/// Insertion values: k_low, v_low, next, key, value.
const IV_KL: usize = 0;
const IV_VL: usize = 1;
const IV_NL: usize = 2;
const IV_K: usize = 3;
const IV_V: usize = 4;

/// The own relation of `op` into `w`. Its permutations go into `pool`, which
/// the caller builds once every permutation of the circuit is known (`e_out`
/// is the pool's output export, reserved by the caller).
#[allow(clippy::too_many_arguments)]
pub fn own_relation(
    w: &mut Wiring<Fp>,
    pool: &mut Pool<Fp>,
    e_out: usize,
    e_zero: usize,
    gfam: usize,
    op: &Op,
    key: &WalletKey,
    absorb: Option<(usize, [Fp; 4])>,
) -> OwnIdx {
    own_relation_with_head(w, pool, e_out, e_zero, gfam, op, key, absorb, None)
}

#[allow(clippy::too_many_arguments)]
fn own_relation_with_head(
    w: &mut Wiring<Fp>,
    pool: &mut Pool<Fp>,
    e_out: usize,
    e_zero: usize,
    gfam: usize,
    op: &Op,
    key: &WalletKey,
    absorb: Option<(usize, [Fp; 4])>,
    predecessor: Option<Fp>,
) -> OwnIdx {
    assert!(
        op.signatures >= 1 && op.signatures <= op.statement_perms,
        "{}: each signature signs a statement digest",
        op.label
    );
    assert!(op.insertions <= 2, "{}: two insertions at most", op.label);
    assert!(
        predecessor.is_none() || op.statement_perms >= op.signatures + 2,
        "each signature must cover the predecessor and kind absorption"
    );
    let head = predecessor.map(|value| head_context(w, gfam, op, value));
    let e_start = constant_entries(
        w,
        gfam,
        "pool start states",
        &[vec![Fp::ZERO, Fp::ZERO, Fp::from(7u64)], vec![Fp::ZERO; 3]],
    );
    // The statement sponge: (0, 0, 7), two values absorbed per permutation;
    // with `absorb`, its first two permutations take the four values read
    // from that export (Bootstrap's table commitment, which the credential
    // signs). A head context is absorbed in the third permutation, before
    // every signed digest; all later digests inherit it through the chain.
    let mut statement = Vec::with_capacity(op.statement_perms);
    for i in 0..op.statement_perms {
        let (ab, from) = match (absorb, head, predecessor) {
            (Some((e, vals)), _, _) if i < 2 => (
                [vals[2 * i], vals[2 * i + 1]],
                [Some((e, 2 * i)), Some((e, 2 * i + 1))],
            ),
            (_, Some((_, e)), Some(value)) if i == 2 => (
                [value, Fp::from(op.kind as u64)],
                [Some((e, 0)), Some((e, 1))],
            ),
            _ => (
                [
                    Fp::from(1000 + i as u64).square(),
                    Fp::from(2000 + i as u64).square(),
                ],
                [None, None],
            ),
        };
        let q = match statement.last() {
            None => pool.chain(
                Src3::Entry(e_start, 0),
                [Fp::ZERO, Fp::ZERO, Fp::from(7u64)],
                ab,
                from,
            ),
            Some(&prev) => pool.chain(Src3::Out(prev), pool.out(prev), ab, from),
        };
        statement.push(q);
    }
    // The indexed-tree insertions, as stage A's `insertion`.
    let insertions = op.insertions;
    let e_leaf = (insertions > 0).then(|| w.reserve());
    let mut ins_vals = vec![vec![Fp::ZERO; 2]; 5];
    let mut root_pairs = Vec::new();
    let leaf_kind = |j: usize| -> [usize; 3] {
        match j {
            0 => [IV_KL, IV_VL, IV_NL],
            1 => [IV_KL, IV_VL, IV_K],
            2 => [IV_K, IV_V, IV_NL],
            _ => [IV_K, IV_V, IV_KL],
        }
    };
    for t in 0..insertions {
        let seed = 11 + t as u64;
        let (lo, hi) = (
            seed.wrapping_mul(0x9e37_79b9) & 0xffff_ffff,
            seed.wrapping_mul(0x85eb_ca6b).wrapping_add(7) & 0xffff_ffff,
        );
        let (k_low, v_low, next) = (
            Fp::from(seed * 1000 + 1),
            Fp::from(seed + 17),
            Fp::from(seed * 1000 + 999),
        );
        let (key, value) = (Fp::from(seed * 1000 + 500), Fp::from(seed + 99));
        for (cell, v) in [
            (IV_KL, k_low),
            (IV_VL, v_low),
            (IV_NL, next),
            (IV_K, key),
            (IV_V, value),
        ] {
            ins_vals[cell][t] = v;
        }
        let vals = [k_low, v_low, next, key, value];
        let leaf_in = |j: usize| -> [Fp; 3] {
            let c = leaf_kind(j);
            [vals[c[0]], vals[c[1]], vals[c[2]] + Fp::from(LEAF_DOMAIN)]
        };
        let leaf_perm = |pool: &mut Pool<Fp>, j: usize| {
            pool.chain(
                Src3::Entry(e_leaf.expect("an insertion's leaf export"), 6 * t + j),
                leaf_in(j),
                [Fp::ZERO; 2],
                [Some((e_zero, 0)); 2],
            )
        };
        let path_root = |pool: &mut Pool<Fp>,
                         start: Src3,
                         start_val: [Fp; 3],
                         idx: u64,
                         sibs: &[Fp]|
         -> usize {
            let (mut src, mut val, mut last) = (start, start_val, 0);
            for (l, sib) in sibs.iter().enumerate() {
                last = pool.node(src, val, (idx >> l) & 1 == 1, *sib);
                src = Src3::Out(last);
                val = pool.out(last);
            }
            last
        };
        let mut smt = Smt::new(DEPTH);
        smt.set_leaf(lo, leaf(k_low, v_low, next));
        let root0 = smt.root();
        let old = leaf_perm(pool, 0);
        let r0 = path_root(pool, Src3::Out(old), pool.out(old), lo, &smt.path(lo));
        assert_eq!(pool.out(r0)[0], root0, "root before the insertion");
        smt.set_leaf(lo, leaf(k_low, v_low, key));
        let new_low = leaf_perm(pool, 1);
        let r1 = path_root(
            pool,
            Src3::Out(new_low),
            pool.out(new_low),
            lo,
            &smt.path(lo),
        );
        let r1b = path_root(
            pool,
            Src3::Entry(e_start, 1),
            [Fp::ZERO; 3],
            hi,
            &smt.path(hi),
        );
        assert_eq!(pool.out(r1)[0], pool.out(r1b)[0], "r1 = r1b");
        smt.set_leaf(hi, leaf(key, value, next));
        let new_leaf = leaf_perm(pool, 2);
        let r2 = path_root(
            pool,
            Src3::Out(new_leaf),
            pool.out(new_leaf),
            hi,
            &smt.path(hi),
        );
        assert_eq!(pool.out(r2)[0], smt.root(), "root after the insertion");
        for j in 3..6 {
            let _ = leaf_perm(pool, j);
        }
        root_pairs.push((r1, r1b));
    }
    // Insertion values and the leaf inputs (links into them, no cells); none
    // without insertions (Bootstrap's zero state has empty trees).
    let (ins, roots) = match e_leaf {
        None => (None, None),
        Some(e_leaf) => {
            let (ins, roots) =
                insertion_arrays(w, gfam, e_leaf, e_out, pool, &ins_vals, &root_pairs);
            (Some(ins), Some(roots))
        }
    };
    let head = head.map(|(context, _)| {
        let last = *statement.last().expect("a signed statement");
        head_output(w, gfam, e_out, last, pool.out(last));
        HeadIdx { context }
    });
    let mut own = signed_and_small(w, pool, e_out, gfam, op, key, statement, ins, roots);
    own.head = head;
    own
}

/// The insertions' value array, its leaf-input export and the root-equality
/// reads (two per insertion). Returns (the values array, the roots array).
fn insertion_arrays(
    w: &mut Wiring<Fp>,
    gfam: usize,
    e_leaf: usize,
    e_out: usize,
    pool: &Pool<Fp>,
    ins_vals: &[Vec<Fp>],
    root_pairs: &[(usize, usize)],
) -> (usize, usize) {
    let insertions = root_pairs.len();
    let leaf_kind = |j: usize| -> [usize; 3] {
        match j {
            0 => [IV_KL, IV_VL, IV_NL],
            1 => [IV_KL, IV_VL, IV_K],
            2 => [IV_K, IV_V, IV_NL],
            _ => [IV_K, IV_V, IV_KL],
        }
    };
    let ins = w.push(Array {
        name: "insertion values",
        family: gfam,
        rho: 1,
        r_count: insertions,
        fixed: false,
        lookups: Vec::new(),
        widths: vec![255; 5],
        rows: Vec::new(),
        values: ins_vals.to_vec(),
    });
    let n_leaf = 6 * insertions;
    let rho_l = n_leaf.next_power_of_two().trailing_zeros() as usize;
    let leaves = w.push(Array {
        name: "leaf inputs",
        family: gfam,
        rho: rho_l,
        r_count: n_leaf,
        fixed: false,
        lookups: Vec::new(),
        widths: Vec::new(),
        rows: Vec::new(),
        values: Vec::new(),
    });
    let pick = |lane: usize, cell: usize| -> Lin<Fp> {
        link(
            ins,
            cell,
            (0..1usize << rho_l)
                .map(|r| (r < n_leaf && leaf_kind(r % 6)[lane] == cell).then_some(r / 6))
                .collect(),
            Fp::ONE,
        )
    };
    let lane_of = |lane: usize| -> Lin<Fp> {
        [IV_KL, IV_VL, IV_NL, IV_K, IV_V]
            .iter()
            .fold(Vec::new(), |acc, c| plus(&acc, &pick(lane, *c)))
    };
    let leaf_dom = constant(
        (0..1usize << rho_l)
            .map(|r| {
                if r < n_leaf {
                    Fp::from(LEAF_DOMAIN)
                } else {
                    Fp::ZERO
                }
            })
            .collect(),
    );
    w.set_export(
        e_leaf,
        leaves,
        vec![lane_of(0), lane_of(1), plus(&lane_of(2), &leaf_dom)],
    );
    // r1 = r1b: two reads of the pool's outputs, lane 0 equal.
    let mut rv = vec![vec![Fp::ZERO; 2]; 6];
    for (t, (r1, r1b)) in root_pairs.iter().enumerate() {
        let (a, b) = (pool.out(*r1), pool.out(*r1b));
        for k in 0..3 {
            rv[k][t] = a[k];
            rv[3 + k][t] = b[k];
        }
    }
    let roots = w.push(Array {
        name: "root equality",
        family: gfam,
        rho: 1,
        r_count: insertions,
        fixed: false,
        lookups: Vec::new(),
        widths: vec![255; 6],
        rows: vec![[
            plus(&own(0, 2), &scaled(&own(3, 2), -Fp::ONE)),
            constant(vec![Fp::ONE; 2]),
            Vec::new(),
        ]],
        values: rv,
    });
    w.import(
        roots,
        vec![own(0, 2), own(1, 2), own(2, 2)],
        (0..2)
            .map(|t| root_pairs.get(t).map(|p| (e_out, p.0)))
            .collect(),
    );
    w.import(
        roots,
        vec![own(3, 2), own(4, 2), own(5, 2)],
        (0..2)
            .map(|t| root_pairs.get(t).map(|p| (e_out, p.1)))
            .collect(),
    );
    (ins, roots)
}

/// The own relation's signed messages (the last statement digests, one per
/// signature: SHA-256, the comb) and its small blocks.
#[allow(clippy::too_many_arguments)]
fn signed_and_small(
    w: &mut Wiring<Fp>,
    pool: &Pool<Fp>,
    e_out: usize,
    gfam: usize,
    op: &Op,
    key: &WalletKey,
    statement: Vec<usize>,
    _ins: Option<usize>,
    _roots: Option<usize>,
) -> OwnIdx {
    let digest_perms = statement[op.statement_perms - op.signatures..].to_vec();
    let messages: Vec<Fp> = digest_perms.iter().map(|p| pool.out(*p)[0]).collect();
    let sigs = messages.len();
    // One instance per signature: a range of 2^1 for Send's one and
    // Receive's two, 2^2 for Bootstrap's three.
    let spi = rho_for(sigs);
    let sfam = w.family(spi, sigs);
    let sha_at = w.arrays.len();
    let Sha {
        arrays: sha_arrays,
        tables: sha_tables,
        digests,
    } = sha::sha(sha_at, sfam, spi, gfam, &messages);
    w.arrays.extend(sha_arrays);
    w.tables.extend(sha_tables);
    let n = p256::n();
    let (d, q) = (&key.d, &key.q);
    let inputs: Vec<(p256::Point, BigUint, BigUint, BigUint)> = digests
        .iter()
        .enumerate()
        .map(|(k, dg)| {
            let z = BigUint::from_bytes_be(dg);
            let sig = p256::sign(
                d,
                &z,
                &p256::scalar_below(&format!("receive-nonce-{k}"), &n),
            );
            (q.clone(), z, sig.r, sig.s)
        })
        .collect();
    let comb_at = w.arrays.len();
    let Comb {
        arrays: comb_arrays,
        tables: comb_tables,
        ..
    } = nonnative::comb(comb_at, sfam, spi, gfam, &inputs);
    w.arrays.extend(comb_arrays);
    w.tables.extend(comb_tables);
    let zs: Vec<BigUint> = inputs.iter().map(|x| x.1.clone()).collect();
    crate::wired::digest_limbs(
        &mut w.arrays,
        sha_at + sha::A_OUT,
        comb_at + nonnative::A_VALUE,
        &zs,
    );
    // m reads a digest's output: (m, j1, j2) at the last message word.
    let msg_a = sha_at + sha::A_MSG;
    let (rho_m, msg_acc) = (w.arrays[msg_a].rho, w.arrays[msg_a].cells() - 1);
    let slots_m = w.slots(msg_a);
    let mut junk = vec![vec![Fp::ZERO; slots_m]; 2];
    let mut from = vec![None; slots_m];
    for (p, perm) in digest_perms.iter().enumerate() {
        let i = (p << rho_m) | 7;
        junk[0][i] = pool.out(*perm)[1];
        junk[1][i] = pool.out(*perm)[2];
        from[i] = Some((e_out, *perm));
    }
    let j0 = w.arrays[msg_a].cells();
    w.arrays[msg_a].values.extend(junk);
    w.arrays[msg_a].widths.extend([255, 255]);
    w.import(
        msg_a,
        vec![
            own(msg_acc, 1 << rho_m),
            own(j0, 1 << rho_m),
            own(j0 + 1, 1 << rho_m),
        ],
        from,
    );
    // The small blocks.
    let _comparisons = comparisons(w, gfam, op.comparisons);
    u128_checks(w, gfam, op.u128s);
    let _bytes = (op.bytes > 0).then(|| byte_encodings(w, gfam, op.bytes));
    logic_rows(w, gfam, op.logic);
    OwnIdx {
        pool: PoolIdx { input: 0, perms: 0 },
        statement,
        #[cfg(test)]
        insertion_values: _ins,
        #[cfg(test)]
        roots: _roots,
        comb: comb_at,
        #[cfg(test)]
        comparisons: _comparisons,
        #[cfg(test)]
        bytes: _bytes,
        head: None,
    }
}

fn field_modulus() -> BigUint {
    BigUint::from_bytes_le((-Fp::ONE).to_repr().as_ref()) + 1u32
}

/// `count` comparisons a < b of canonical field elements, sound over the integers:
/// a, b, d = b - a - 1 and c = p - 1 - b as three limbs each (88, 88, 79 bits)
/// of range-checked 11-bit chunks; a and b equal their limbs (mod p); and the
/// identities a + d + 1 = b and b + c = p - 1 limb by limb with boolean
/// carries (every limb sum stays far below p, so they hold over the
/// integers). Then b <= p - 1 is canonical and a < b. (Stage A's gadget checks
/// b - a - 1 = d only mod p with d < 2^255, which every field element meets:
/// a = p - 1, b = 0 passes.)
fn comparisons(w: &mut Wiring<Fp>, gfam: usize, count: usize) -> usize {
    let rho = rho_for(count);
    let n = 1usize << rho;
    let lw = [88usize, 88, 79];
    let cw: Vec<Vec<usize>> = lw.iter().map(|x| chunk_widths(*x)).collect();
    let per = cw.iter().map(|c| c.len()).sum::<usize>();
    // Cells: a, b, carries c0 c1 e0 e1, then four values' chunks (a, b, d, c).
    let (ca, cb_, car) = (0usize, 1usize, 2usize);
    let chunk0 = 6;
    let cells = chunk0 + 4 * per;
    let limb_first =
        |v: usize, k: usize| chunk0 + v * per + cw[..k].iter().map(|c| c.len()).sum::<usize>();
    let p = field_modulus();
    let pm1 = &p - 1u32;
    let limb = |x: &BigUint, k: usize| -> BigUint {
        (x >> (88 * k)) & ((BigUint::from(1u32) << lw[k]) - 1u32)
    };
    let mut v = vec![vec![Fp::ZERO; n]; cells];
    for i in 0..count {
        let a = p256::scalar_below(&format!("cmp-a-{i}"), &(&p >> 1));
        let b = &a + 1u32 + p256::scalar_below(&format!("cmp-d-{i}"), &pow2(200));
        let d = &b - &a - 1u32;
        let c = &pm1 - &b;
        v[ca][i] = fp_u(&a);
        v[cb_][i] = fp_u(&b);
        for (vi, x) in [&a, &b, &d, &c].into_iter().enumerate() {
            for k in 0..3 {
                for (j, val) in chunk_values(&limb(x, k), &cw[k]).into_iter().enumerate() {
                    v[limb_first(vi, k) + j][i] = val;
                }
            }
        }
        let c0 = (limb(&a, 0) + limb(&d, 0) + 1u32) >> 88;
        let c1 = (limb(&a, 1) + limb(&d, 1) + &c0) >> 88;
        let e0 = (limb(&b, 0) + limb(&c, 0)) >> 88;
        let e1 = (limb(&b, 1) + limb(&c, 1) + &e0) >> 88;
        for (k, x) in [c0, c1, e0, e1].iter().enumerate() {
            v[car + k][i] = fp_u(x);
        }
    }
    let ones = vec![Fp::ONE; n];
    let lin = |l: Lin<Fp>| -> [Lin<Fp>; 3] { [l, constant(ones.clone()), Vec::new()] };
    let lv = |vi: usize, k: usize| recompose(limb_first(vi, k), &cw[k], n);
    let c = |x: &BigUint| constant(vec![fp_u(x); n]);
    let o = |k: usize| own::<Fp>(k, n);
    let neg = |l: &Lin<Fp>| scaled(l, -Fp::ONE);
    let two88 = fp_u(&pow2(88));
    let mut rows = Vec::new();
    for (vi, cell) in [(0usize, ca), (1, cb_)] {
        let mut r = o(cell);
        for k in 0..3 {
            r = plus(&r, &scaled(&lv(vi, k), -fp_u(&pow2(88 * k))));
        }
        rows.push(lin(r));
    }
    // a + d + 1 = b, limb by limb (values a 0, b 1, d 2).
    rows.push(lin(plus(
        &plus(
            &plus(&plus(&lv(0, 0), &lv(2, 0)), &c(&BigUint::from(1u32))),
            &neg(&lv(1, 0)),
        ),
        &scaled(&o(car), -two88),
    )));
    rows.push(lin(plus(
        &plus(&plus(&plus(&lv(0, 1), &lv(2, 1)), &o(car)), &neg(&lv(1, 1))),
        &scaled(&o(car + 1), -two88),
    )));
    rows.push(lin(plus(
        &plus(&plus(&lv(0, 2), &lv(2, 2)), &o(car + 1)),
        &neg(&lv(1, 2)),
    )));
    // b + c = p - 1, limb by limb (c is value 3).
    rows.push(lin(plus(
        &plus(&plus(&lv(1, 0), &lv(3, 0)), &neg(&c(&limb(&pm1, 0)))),
        &scaled(&o(car + 2), -two88),
    )));
    rows.push(lin(plus(
        &plus(
            &plus(&plus(&lv(1, 1), &lv(3, 1)), &o(car + 2)),
            &neg(&c(&limb(&pm1, 1))),
        ),
        &scaled(&o(car + 3), -two88),
    )));
    rows.push(lin(plus(
        &plus(&plus(&lv(1, 2), &lv(3, 2)), &o(car + 3)),
        &neg(&c(&limb(&pm1, 2))),
    )));
    for k in 0..4 {
        rows.push([o(car + k), o(car + k), o(car + k)]);
    }
    let mut lookups = Vec::new();
    for vi in 0..4 {
        for k in 0..3 {
            for (j, width) in cw[k].iter().enumerate() {
                range_lookups(&mut lookups, limb_first(vi, k) + j, *width, n);
            }
        }
    }
    let mut widths = vec![255u16, 255, 1, 1, 1, 1];
    for _ in 0..4 {
        widths.extend(cw.iter().flatten().map(|x| *x as u16));
    }
    w.push(Array {
        name: "comparison",
        family: gfam,
        rho,
        r_count: count,
        fixed: false,
        lookups,
        widths,
        rows,
        values: v,
    })
}

/// `count` u128 values, each recomposed from 128-bit range chunks.
fn u128_checks(w: &mut Wiring<Fp>, gfam: usize, count: usize) -> usize {
    let rho = rho_for(count);
    let n = 1usize << rho;
    let wd = chunk_widths(128);
    let mut v = vec![vec![Fp::ZERO; n]; 1 + wd.len()];
    for i in 0..count {
        let x = BigUint::from(0x0123_4567_89ab_cdef_u128.wrapping_mul(i as u128 + 3));
        v[0][i] = fp_u(&x);
        for (c, val) in chunk_values(&x, &wd).into_iter().enumerate() {
            v[1 + c][i] = val;
        }
    }
    let rows = vec![[
        plus(&own(0, n), &scaled(&recompose(1, &wd, n), -Fp::ONE)),
        constant(vec![Fp::ONE; n]),
        Vec::new(),
    ]];
    let mut lookups = Vec::new();
    for (c, width) in wd.iter().enumerate() {
        range_lookups(&mut lookups, 1 + c, *width, n);
    }
    let mut widths = vec![128u16];
    widths.extend(wd.iter().map(|x| *x as u16));
    w.push(Array {
        name: "u128 check",
        family: gfam,
        rho,
        r_count: count,
        fixed: false,
        lookups,
        widths,
        rows,
        values: v,
    })
}

/// `count` field elements re-encoded as their 32 canonical bytes: x equals the
/// bytes' sum (mod p), and the bytes as an integer X stay at most p - 1:
/// c = p - 1 - X in three range-checked limbs (88, 88, 79 bits) with
/// X + c = p - 1 limb by limb over boolean carries (every limb sum is far
/// below p, so the identities hold over the integers). Without it a value
/// below 2^256 - p has a second encoding, x + p (stage A's recorded circuit
/// leaves this out; its cost model counts it).
fn byte_encodings(w: &mut Wiring<Fp>, gfam: usize, count: usize) -> usize {
    let rho = rho_for(count);
    let n = 1usize << rho;
    let lw = [88usize, 88, 79];
    let cw: Vec<Vec<usize>> = lw.iter().map(|x| chunk_widths(*x)).collect();
    let (e0, chunk0) = (33usize, 35usize);
    let first = |k: usize| chunk0 + cw[..k].iter().map(|c| c.len()).sum::<usize>();
    let cells = chunk0 + cw.iter().map(|c| c.len()).sum::<usize>();
    let pm1 = field_modulus() - 1u32;
    let limb = |x: &BigUint, k: usize| -> BigUint {
        (x >> (88 * k)) & ((BigUint::from(1u32) << lw[k]) - 1u32)
    };
    let mut v = vec![vec![Fp::ZERO; n]; cells];
    for i in 0..count {
        let x = Fp::from(31 + i as u64).square().square();
        v[0][i] = x;
        for (k, byte) in x.to_repr().as_ref().iter().enumerate() {
            v[1 + k][i] = Fp::from(*byte as u64);
        }
        let xi = BigUint::from_bytes_le(x.to_repr().as_ref());
        let c = &pm1 - &xi;
        for k in 0..3 {
            for (j, val) in chunk_values(&limb(&c, k), &cw[k]).into_iter().enumerate() {
                v[first(k) + j][i] = val;
            }
        }
        let c0 = (limb(&xi, 0) + limb(&c, 0)) >> 88;
        let c1 = (limb(&xi, 1) + limb(&c, 1) + &c0) >> 88;
        v[e0][i] = fp_u(&c0);
        v[e0 + 1][i] = fp_u(&c1);
    }
    let ones = vec![Fp::ONE; n];
    let lin = |l: Lin<Fp>| -> [Lin<Fp>; 3] { [l, constant(ones.clone()), Vec::new()] };
    let o = |k: usize| own::<Fp>(k, n);
    let bytes = |lo: usize, hi: usize| {
        (lo..hi).fold(Vec::new(), |acc, k| {
            plus(&acc, &scaled(&o(1 + k), fp_u(&pow2(8 * (k - lo)))))
        })
    };
    let xl = [bytes(0, 11), bytes(11, 22), bytes(22, 32)];
    let cl = |k: usize| recompose(first(k), &cw[k], n);
    let pl = |k: usize| constant(vec![-fp_u(&limb(&pm1, k)); n]);
    let two88 = -fp_u(&pow2(88));
    let rec = (0..32).fold(Vec::new(), |acc, k| {
        plus(&acc, &scaled(&o(1 + k), fp_u(&pow2(8 * k))))
    });
    let rows = vec![
        lin(plus(&o(0), &scaled(&rec, -Fp::ONE))),
        lin(plus(
            &plus(&plus(&xl[0], &cl(0)), &pl(0)),
            &scaled(&o(e0), two88),
        )),
        lin(plus(
            &plus(&plus(&plus(&xl[1], &cl(1)), &o(e0)), &pl(1)),
            &scaled(&o(e0 + 1), two88),
        )),
        lin(plus(&plus(&plus(&xl[2], &cl(2)), &o(e0 + 1)), &pl(2))),
        [o(e0), o(e0), o(e0)],
        [o(e0 + 1), o(e0 + 1), o(e0 + 1)],
    ];
    let mut lookups = Vec::new();
    for k in 0..32 {
        range_lookups(&mut lookups, 1 + k, 8, n);
    }
    for k in 0..3 {
        for (j, width) in cw[k].iter().enumerate() {
            range_lookups(&mut lookups, first(k) + j, *width, n);
        }
    }
    let mut widths = vec![255u16];
    widths.extend([8u16; 32]);
    widths.extend([1u16, 1]);
    widths.extend(cw.iter().flatten().map(|x| *x as u16));
    w.push(Array {
        name: "byte encoding",
        family: gfam,
        rho,
        r_count: count,
        fixed: false,
        lookups,
        widths,
        rows,
        values: v,
    })
}

/// `count` logic triples: a, b boolean, ab = a b.
fn logic_rows(w: &mut Wiring<Fp>, gfam: usize, count: usize) -> usize {
    let rho = rho_for(count);
    let n = 1usize << rho;
    let mut v = vec![vec![Fp::ZERO; n]; 3];
    for i in 0..count {
        let (a, b) = ((5 + i) % 3 == 0, (5 + i) % 5 == 0);
        v[0][i] = Fp::from(a as u64);
        v[1][i] = Fp::from(b as u64);
        v[2][i] = Fp::from((a && b) as u64);
    }
    let rows = vec![
        [own(0, n), own(0, n), own(0, n)],
        [own(1, n), own(1, n), own(1, n)],
        [own(0, n), own(1, n), own(2, n)],
    ];
    w.push(Array {
        name: "logic",
        family: gfam,
        rho,
        r_count: count,
        fixed: false,
        lookups: Vec::new(),
        widths: vec![1; 3],
        rows,
        values: v,
    })
}

/// Receive's own relation as a circuit by itself (its pool built here).
pub fn own_circuit() -> (Wiring<Fp>, OwnIdx) {
    own_circuit_of(&Op::RECEIVE)
}

/// `op`'s own relation as a circuit by itself (its pool built here).
pub fn own_circuit_of(op: &Op) -> (Wiring<Fp>, OwnIdx) {
    let mut w = Wiring::<Fp>::default();
    let gfam = w.family(0, 1);
    let e_out = w.reserve();
    let e_zero = constant_entries(&mut w, gfam, "zero word", &[vec![Fp::ZERO]]);
    let mut pool = Pool::new(Fp::from(NODE_DOMAIN));
    let mut own = own_relation(
        &mut w,
        &mut pool,
        e_out,
        e_zero,
        gfam,
        op,
        &WalletKey::stand_in(),
        None,
    );
    let mut rng = SpikeRng::new(b"own relation pool");
    own.pool = pool.build(&mut w, e_out, &mut rng);
    (w, own)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::r1cs::{Circuit, Instance, Witness};
    use crate::uniform::UniformCircuit;
    use iroha_pasta::Eq as Vesta;

    /// A sealed wiring is the same wiring: with rows pushed onto arrays
    /// already added, arrays added straight onto the list and an array taken
    /// back out, it gives back the builder's form term for term, builds the
    /// same circuit, witness and row account as the unsealed wiring's build
    /// in the builder's form (chunked lookups relinked in both), and holds
    /// its templates in well under the bytes of the builder's form.
    #[test]
    fn a_sealed_wiring_is_the_same_wiring_in_less_memory() {
        use crate::fs::SpikeRng;
        fn wire(mut w: Wiring<Fp>) -> Wiring<Fp> {
            let (fam, tfam, n) = (w.family(3, 6), w.family(0, 1), 4);
            let table = w.push(Array {
                name: "range table",
                family: tfam,
                rho: 11,
                r_count: 2048,
                fixed: true,
                lookups: Vec::new(),
                widths: vec![11],
                rows: Vec::new(),
                values: vec![(0..2048u64).map(Fp::from).collect()],
            });
            w.tables.push((table, 0));
            let mut rng = SpikeRng::new(b"sealed wiring");
            let ranged = |rng: &mut SpikeRng| {
                let slots = 8 * n;
                let mut cells = vec![vec![Fp::ZERO; slots]; 3];
                for i in (0..slots).filter(|i| (i >> 2) < 6 && (i & 3) < 3) {
                    (cells[0][i], cells[1][i]) = (rng.below(11), rng.below(11));
                    cells[2][i] = cells[0][i] + cells[1][i];
                }
                let sum = || plus(&own(0, n), &own(1, n));
                Array {
                    name: "ranged values",
                    family: fam,
                    rho: 2,
                    r_count: 3,
                    fixed: false,
                    lookups: vec![(0, vec![own(0, n)]), (0, vec![own(1, n)])],
                    widths: vec![11, 11, 12],
                    rows: (0..6)
                        .map(|_| [sum(), constant(vec![Fp::ONE; n]), own(2, n)])
                        .collect(),
                    values: cells,
                }
            };
            for round in 0..150 {
                let a = w.push(ranged(&mut rng));
                // A gadget's later row on an array already in the wiring.
                w.arrays[a].rows.push([
                    own(2, n),
                    constant(vec![Fp::ONE; n]),
                    plus(&own(0, n), &own(1, n)),
                ]);
                if round % 3 == 0 {
                    w.arrays.push(ranged(&mut rng));
                }
                if round % 5 == 0 {
                    w.push(ranged(&mut rng));
                    assert!(w.pop().is_some_and(|array| array.rows.len() == 6));
                }
            }
            w
        }
        let sealed = wire(Wiring::sealed());
        assert!(sealed.arrays.len() == 201);
        assert!(
            sealed.arrays[..128]
                .iter()
                .all(|array| array.rows.is_empty() && array.lookups.is_empty()),
            "sealed arrays hold no builder rows"
        );
        // The builder's form back, term for term.
        let (back, ..) = sealed.finish();
        let (plain, ..) = wire(Wiring::default()).finish();
        assert_eq!(back.len(), plain.len());
        let same = |a: &Lin<Fp>, b: &Lin<Fp>| {
            a.len() == b.len()
                && a.iter()
                    .zip(b)
                    .all(|(a, b)| a.src == b.src && a.coef[..] == b.coef[..])
        };
        for (back, plain) in back.iter().zip(&plain) {
            assert_eq!(back.rows.len(), plain.rows.len());
            assert_eq!(back.lookups.len(), plain.lookups.len());
            for (a, b) in back.rows.iter().zip(&plain.rows) {
                assert!((0..3).all(|mat| same(&a[mat], &b[mat])));
            }
            for (a, b) in back.lookups.iter().zip(&plain.lookups) {
                assert!(a.0 == b.0 && a.1.len() == b.1.len());
                assert!(a.1.iter().zip(&b.1).all(|(a, b)| same(a, b)));
            }
        }
        // The same circuit from the packed store and from the builder's form.
        let (arrays, templates, pi, counts, tables, copies) =
            wire(Wiring::sealed()).finish_sealed();
        // The native build's own entry, handed the sealed templates.
        let (packed, packed_io, packed_witness, packed_fill) =
            UniformCircuit::build_rows_grouped::<3>(
                "sealed wiring",
                arrays,
                pi,
                counts,
                tables,
                copies,
                13,
                4,
                b"sealed wiring",
                None,
                |_| {},
                Some(templates),
                None,
            );
        let packed_witness = packed_witness.expect("dense witness requested");
        let (arrays, pi, counts, tables, copies) = wire(Wiring::default()).finish();
        let (built, io, witness, fill) = UniformCircuit::build_rows_grouped_with_release::<3>(
            "sealed wiring",
            arrays,
            pi,
            counts,
            tables,
            copies,
            13,
            4,
            b"sealed wiring",
            None,
            |_| {},
        );
        assert!(packed.templates_packed() && !built.templates_packed());
        assert_eq!(packed.program_digest(), built.program_digest());
        assert_eq!(packed.layout(), built.layout());
        assert!(packed_witness.w == witness.w && packed_io.io == io.io);
        assert_eq!(packed_fill, fill);
        // What each wiring holds when it is complete.
        let held = |sealed: bool| {
            let (w, _, net) = crate::prof::counted::thread_peak(|| {
                wire(if sealed {
                    Wiring::sealed()
                } else {
                    Wiring::default()
                })
            });
            drop(w);
            net
        };
        let (sealed, plain) = (held(true), held(false));
        assert!(
            2 * sealed < plain,
            "a sealed wiring of {sealed} B against {plain} B in the builder's form"
        );
    }

    #[test]
    fn repeated_fold_slot_reuses_the_scalar_verifiers_matrix_evaluation() {
        use crate::{deferral, r1cs, spartan, verifier};
        use iroha_pasta::Ep as Pallas;
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };

        let shape = r1cs::Shape {
            label: "fresh matrix claim",
            sx: 12,
            row_bits: 2,
            col_bits: 10,
            k: 3,
        };
        let kinds: [_; deferral::MAX_KINDS] = std::array::from_fn(|_| toy_kind(shape));
        let mut poly = deferral::MatPoly::new(kinds);
        let acc = sample_acc(&poly, b"noncorner inherited matrix claim");
        // The fold's private first-phase mask, one element per coordinate.
        let mask = deferral::test_mask::<Fq>(poly.n());
        let evaluations = Arc::new(AtomicUsize::new(0));
        let own_kind = &mut poly.kinds[ARCHIVE_SENT];
        let calls = evaluations.clone();
        own_kind.eval = Box::new(move |_, rx, ry| {
            calls.fetch_add(1, Ordering::Relaxed);
            r1cs::matrix_evals(&shape, rx, ry)
        });
        // The restriction has its own batched evaluator, like an installed
        // program. Count only stand-alone tape evaluations for the fresh claim.
        own_kind.eval_many = Some(Box::new(move |points| {
            points
                .iter()
                .map(|(_, rx, ry)| r1cs::matrix_evals(&shape, rx, ry))
                .collect()
        }));

        let gens = crate::ipa::Gens::<Pallas>::new(shape.cols());
        let (mut inst, wit, _) = verifier::instance(shape, &gens, 0, 32, b"fresh fold proof");
        inst.io.extend(acc.point.iter().chain([&acc.value]));
        let mut rng = SpikeRng::new(b"fresh fold prover");
        let (proof, _) = spartan::prove(&shape, &gens, &inst, &wit, &mut rng);
        let tr = verifier::trace(&shape, &gens, &inst, &proof, &[], &spartan::Link::None);
        assert!(tr.accepts);
        let mut values = verifier::shared_values(&tr, &proof, &[]);
        let kind_at = values.len();
        values.extend([0, 0, 1]); // ArchiveSent.
        let build = |poly: &deferral::MatPoly<Fq>, corrupt_scalar: bool| {
            let mut w = Wiring::default();
            let gfam = w.family(0, 1);
            let shared = native_binding(&mut w, gfam, Fq::from(7), &values);
            let sc = scalar_into(
                &mut w,
                gfam,
                shared,
                0,
                &shape,
                &inst,
                &proof,
                &[],
                &tr,
                &|rx, ry| (poly.kinds[ARCHIVE_SENT].eval)(&[Fq::ZERO; 2], rx, ry),
            );
            if corrupt_scalar {
                w.arrays[sc.side + crate::scalar::S_GLUE].values[crate::scalar::M1][0] += Fq::ONE;
            }
            defer_into(
                &mut w,
                gfam,
                poly,
                &[(&shape, &inst, &tr, &sc, &acc)],
                &[(ARCHIVE_SENT, KindSet::Fixed)],
                (shared, kind_at),
                &mask,
            )
        };
        let fold = build(&poly, false);
        assert_eq!(evaluations.load(Ordering::Relaxed), 1);
        assert_eq!(fold.claims[1], fold.claims[3]);
        assert_eq!(fold.claims[1].value, poly.eval(&fold.claims[1].point));
        let output = deferral::fold_output(&fold.claims, &fold.mask, &fold.q, rng.scalar());
        assert_eq!(output.value, poly.eval(&output.point));

        // A warm-up hop changes another kind's polynomial. Its inherited
        // claim now needs correction, while the fresh claim still holds.
        poly.kinds[RECEIVE].eval = Box::new(move |_, rx, ry| {
            let (a, b, c) = r1cs::matrix_evals(&shape, rx, ry);
            (a + Fq::ONE, b, c)
        });
        assert_ne!(acc.value, poly.eval(&acc.point));
        let warmup = build(&poly, false);
        assert_eq!(fold.claims, warmup.claims);
        for (t, claim) in warmup.claims.iter().enumerate() {
            assert_eq!(deferral::horner(&warmup.q, Fq::from(t as u64)), claim.value);
        }
        let output = deferral::fold_output(&warmup.claims, &warmup.mask, &warmup.q, rng.scalar());
        assert_ne!(output.value, poly.eval(&output.point));

        let refusal = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            build(&poly, true);
        }))
        .expect_err("a corrupted fresh claim cannot be bent through its node");
        assert!(
            refusal
                .downcast_ref::<String>()
                .is_some_and(|why| why == "fresh claim of proof 0 holds")
        );
    }

    #[test]
    fn archive_receiver_accepts_only_receive_and_send_on_both_curves() {
        fn holds<S: Scalar>(set: KindSet, installed: usize, bits: [u64; 3]) -> bool {
            let stride = kind_stride(installed);
            let words: Vec<_> = (0..stride).map(|b| own(b, 1)).collect();
            let mut rows: Vec<_> = words
                .iter()
                .map(|word| {
                    [
                        word.clone(),
                        plus(&constant(vec![S::ONE]), &scaled(word, -S::ONE)),
                        Vec::new(),
                    ]
                })
                .collect();
            set.append_domain_rows(&mut rows, installed, &words);
            let mut w = Wiring::default();
            let family = w.family(0, 1);
            w.push(Array {
                name: "receiver kind subset",
                family,
                rho: 0,
                r_count: 1,
                fixed: false,
                lookups: Vec::new(),
                widths: vec![1; stride],
                rows,
                values: bits[..stride].iter().map(|b| vec![S::from(*b)]).collect(),
            });
            let (arrays, pi, counts, tables, copies) = w.finish();
            let (circuit, instance, witness) = UniformCircuit::build_with_copies(
                "receiver kind subset",
                arrays,
                pi,
                counts,
                tables,
                copies,
                10,
                16,
                b"archive receiver kind subset",
            );
            let mut values = witness.w;
            let relation = circuit.instantiate(
                &circuit.shape,
                &[S::from(31), S::from(47)],
                Some(&mut values),
            );
            let z = crate::r1cs::z_vector(&circuit.shape, &instance, &Witness { w: values });
            let (a, b, c) = relation.abc(&circuit.shape, &z);
            a.into_iter().zip(b).zip(c).all(|((a, b), c)| a * b == c)
        }
        for installed in [4, crate::deferral::MAX_KINDS] {
            for corner in 0..(1 << kind_stride(installed)) {
                let bits = [corner & 1, (corner >> 1) & 1, (corner >> 2) & 1];
                for set in [KindSet::Any, KindSet::ReceiveOrSend] {
                    let admitted = match set {
                        KindSet::Any => corner < installed as u64,
                        KindSet::ReceiveOrSend => corner < 2,
                        KindSet::Fixed => unreachable!(),
                    };
                    assert_eq!(
                        holds::<Fp>(set, installed, bits),
                        admitted,
                        "{set:?} {bits:?}"
                    );
                    assert_eq!(
                        holds::<Fq>(set, installed, bits),
                        admitted,
                        "{set:?} {bits:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn semantic_mode_io_is_bound_to_the_pair_and_zero_outside_control() {
        use crate::{control::Mode, operation_auth::tests as harness};
        let build = |mode: Option<Mode>, shared_bits: [u64; 2], public: [u64; 2]| {
            let mut w = Wiring::default();
            let family = w.family(0, 1);
            let shared = w.push(Array {
                name: "fixed test link words",
                family,
                rho: 1,
                r_count: 2,
                fixed: true,
                lookups: vec![],
                widths: vec![1],
                rows: vec![],
                values: vec![shared_bits.map(Fp::from).to_vec()],
            });
            let io = bind_mode_io(&mut w, family, mode.map(|m| (m, shared, 0)));
            w.arrays[io].values[0] = public.map(Fp::from).to_vec();
            harness::holds(&harness::finish(w, 10))
        };
        for mode in [Mode::Load, Mode::RefreshTimeAnchor, Mode::Unload] {
            let bits = mode.bits();
            assert!(build(Some(mode), bits, bits));
            assert!(!build(Some(mode), bits, [1 - bits[0], bits[1]]));
        }
        for invalid in [[1, 1], [0, 2], [2, 0]] {
            assert!(!build(Some(Mode::Load), invalid, invalid));
        }
        assert!(build(None, [0, 0], [0, 0]));
        assert!(!build(None, [0, 0], [0, 1]));
        assert!(!build(None, [0, 0], [1, 0]));
    }

    fn accepted(
        c: &UniformCircuit<Fp>,
        inst: &Instance<Fp>,
        gens: &crate::ipa::Gens<Vesta>,
        bad: Vec<Fp>,
    ) -> bool {
        let mut prng = SpikeRng::new(b"full tamper");
        let (proof, _) =
            crate::spartan::prove_circuit(&c.shape, gens, inst, &Witness { w: bad }, &mut prng, c);
        crate::spartan::verify_circuit(&c.shape, gens, inst, &proof.to_bytes(), c).is_ok()
    }

    fn signed_head_relation(
        op: &Op,
        predecessor: Fp,
    ) -> (UniformCircuit<Fp>, Instance<Fp>, Witness<Fp>) {
        let mut w = Wiring::<Fp>::default();
        let gfam = w.family(0, 1);
        let e_out = w.reserve();
        let e_zero = constant_entries(&mut w, gfam, "head zero", &[vec![Fp::ZERO]]);
        let mut pool = Pool::new(Fp::from(NODE_DOMAIN));
        own_relation_with_head(
            &mut w,
            &mut pool,
            e_out,
            e_zero,
            gfam,
            op,
            &WalletKey::stand_in(),
            None,
            Some(predecessor),
        );
        pool.build(&mut w, e_out, &mut SpikeRng::new(b"signed head pool"));
        let (arrays, pi, counts, tables, copies) = w.finish();
        UniformCircuit::build_with_copies(
            "signed-head",
            arrays,
            pi,
            counts,
            tables,
            copies,
            14,
            64,
            b"signed head",
        )
    }

    /// The successor head is a constrained signed digest, not an arbitrary
    /// public input, and a Bootstrap cannot claim a nonzero predecessor.
    #[test]
    fn signed_head_digest_and_bootstrap_predecessor_are_constrained() {
        let (c, inst, wit) = signed_head_relation(&Op::SEND, Fp::from(23));
        let gens = crate::ipa::Gens::<Vesta>::new(c.shape.cols());
        assert!(accepted(&c, &inst, &gens, wit.w.clone()));
        let mut wrong_head = inst.clone();
        wrong_head.io[HEAD_IO] += Fp::ONE;
        assert!(
            !accepted(&c, &wrong_head, &gens, wit.w),
            "a newly generated proof cannot expose another successor head"
        );
        for predecessor in [Fp::ZERO, Fp::from(23)] {
            let (c, inst, wit) = signed_head_relation(&Op::BOOTSTRAP, predecessor);
            assert_eq!(
                accepted(&c, &inst, &gens, wit.w),
                bool::from(predecessor.is_zero()),
                "Bootstrap's signed statement must start without a predecessor"
            );
        }
    }

    #[test]
    fn shared_incoming_evidence_preserves_originals_and_individual_refusals() {
        let shape = crate::r1cs::Shape {
            label: "small incoming slot",
            sx: 10,
            row_bits: 2,
            col_bits: 8,
            k: 2,
        };
        let gens = PairGens {
            p: crate::ipa::Gens::new(shape.cols()),
            s: crate::ipa::Gens::new(shape.cols()),
            defer_p: crate::deferral::MatPoly::new([toy_kind(shape), toy_kind(shape)]),
            defer_s: crate::deferral::MatPoly::new([toy_kind(shape), toy_kind(shape)]),
            keys_p: None,
            keys_s: None,
        };
        let mut pairs = [
            toy_pair(&gens, 0, (shape, shape, 0, b"small wallet predecessor")),
            toy_pair(&gens, 1, (shape, shape, 0, b"small incoming Send")),
        ];
        let mut raw = incoming_encoding(&pairs[1]).bytes;
        {
            let inputs = RecursiveInputs::new(&gens, &pairs);
            assert!(matches!(
                inputs.incoming_generators,
                IncomingGeneratorDecisions::Evaluate
            ));
            let evidence = inputs.incoming();
            assert!(std::ptr::eq(evidence, inputs.incoming()));
            assert_eq!(evidence.wire.bytes, raw);
            // The toy proofs have valid own IPA claims and no circuit IO
            // for the inherited generator claims.
            assert_eq!(evidence.verdicts, [1, 1, 1, 1, 1, 0, 1, 0, 1, 1]);
        }
        let p_value = pairs[1].acc_p.value;
        pairs[1].acc_p.value += Fp::ONE;
        pairs[1].tr_s.accepts = false;
        raw[42..74].fill(255);
        pairs[1].incoming_original = Some(raw.clone());
        let inputs = RecursiveInputs::new(&gens, &pairs);
        let evidence = inputs.incoming();
        assert_eq!(evidence.wire.bytes, raw);
        assert_eq!(evidence.primary_matrix, p_value);
        assert_eq!(evidence.secondary_matrix, pairs[1].acc_s.value);
        assert_eq!(evidence.verdicts, [1, 0, 0, 1, 1, 0, 1, 0, 1, 0]);
    }

    /// Re-sign and re-prove an internally consistent own statement over a
    /// wrong parent. That own relation is valid in isolation, but cannot be
    /// attached to the separately verified predecessor (including when the
    /// wrong head belongs to the other incoming proof).
    #[test]
    #[ignore = "recursive matrix folds require ZKS_SCHEDULE=lean; run with --include-ignored"]
    fn signed_wrong_parent_is_refused_by_recursive_head_binding() {
        use crate::spartan::{Link, prove_linked_circuit, verify_linked_circuit};
        assert!(crate::fs::lean_schedule(), "run with ZKS_SCHEDULE=lean");
        let (gens, pairs) = receive_pairs();
        let parent = pairs[0].inst_p.io[HEAD_IO];
        let payer = pairs[1].inst_p.io[HEAD_IO];
        assert_ne!(parent, payer, "the two verified inputs have distinct heads");
        for (op, input_count) in [(&Op::SEND, 1), (&Op::RECEIVE, 2)] {
            for predecessor in [parent, parent + Fp::ONE, payer] {
                let (own, oi, ow) = signed_head_relation(op, predecessor);
                assert!(
                    accepted(&own, &oi, &gens.p, ow.w),
                    "the own statement is valid and correctly signed for this parent"
                );
                let (w, _) = p_circuit_with_predecessor(
                    op,
                    &gens,
                    &pairs[..input_count],
                    &WalletKey::stand_in(),
                    predecessor,
                );
                let (arrays, pi, counts, tables, copies) = w.finish();
                let (c, inst, wit) = UniformCircuit::build_with_copies(
                    "head-recursive",
                    arrays,
                    pi,
                    counts,
                    tables,
                    copies,
                    14,
                    64,
                    b"head recursive",
                );
                assert_eq!(
                    inst.io[HEAD_IO], oi.io[HEAD_IO],
                    "the recursive circuit contains the same correctly signed own statement"
                );
                let rho = crate::verifier::Fq::from(7).to_repr();
                let mut bound = wit.w.clone();
                c.fill_link(&rho, &mut bound);
                let r = c.binding_r(&bound).expect("the research pair binding");
                let link = Link::First { rho, r };
                let (proof, _, _) = prove_linked_circuit(
                    &c.shape,
                    &gens.p,
                    &inst,
                    &wit,
                    &mut SpikeRng::new(b"recursive head prove"),
                    &link,
                    &c,
                );
                assert_eq!(
                    verify_linked_circuit(&c.shape, &gens.p, &inst, &proof.to_bytes(), &link, &c)
                        .is_ok(),
                    predecessor == parent,
                    "a signed own statement must consume proof 0's authenticated head"
                );
            }
        }
    }

    #[test]
    fn own_relation_holds_proves_and_refuses() {
        let (w, own) = own_circuit();
        assert_eq!(
            own.pool.perms,
            STATEMENT_PERMS + 2 * (6 + 4 * DEPTH),
            "statement sponge and two insertions"
        );
        let (arrays, pi, counts, tables, copies) = w.finish();
        let (c, inst, wit) = UniformCircuit::build_with_copies(
            "own-test",
            arrays,
            pi,
            counts,
            tables,
            copies,
            14,
            4,
            b"own test",
        );
        let shape = c.shape;
        let mut rng = SpikeRng::new(b"own points");
        let ch: Vec<Fp> = vec![rng.scalar(), rng.scalar()];
        let mut w2 = wit.w.clone();
        let rel = c.instantiate(&shape, &ch, Some(&mut w2));
        let z = crate::r1cs::z_vector(&shape, &inst, &Witness { w: w2 });
        let (az, bz, cz) = rel.abc(&shape, &z);
        let bad: Vec<usize> = (0..1 << shape.sx)
            .filter(|x| az[*x] * bz[*x] != cz[*x])
            .collect();
        assert!(
            bad.is_empty(),
            "{} rows fail, first {:?}",
            bad.len(),
            &bad[..bad.len().min(5)]
        );
        let rx: Vec<Fp> = (0..shape.sx).map(|_| rng.scalar()).collect();
        let ry: Vec<Fp> = (0..shape.sz()).map(|_| rng.scalar()).collect();
        let (ex, ey) = (crate::grid::eq_table(&rx), crate::grid::eq_table(&ry));
        let mut evals = [Fp::ZERO; 3];
        for (mat, x, y, v) in c.entries(&ch) {
            evals[mat] += v * ex[x] * ey[y];
        }
        assert_eq!(
            rel.matrix_evals(&shape, &rx, &ry),
            (evals[0], evals[1], evals[2]),
            "compiled evaluation"
        );
        let gens = crate::ipa::Gens::<Vesta>::new(shape.cols());
        let mut prng = SpikeRng::new(b"own prove");
        let (proof, _) = crate::spartan::prove_circuit(&shape, &gens, &inst, &wit, &mut prng, &c);
        assert!(
            crate::spartan::verify_circuit(&shape, &gens, &inst, &proof.to_bytes(), &c).is_ok(),
            "honest"
        );
        let p = own.pool;
        let tamper = |a: usize, k: usize, i: usize| -> bool {
            let mut bad = wit.w.clone();
            bad[c.cell_index(a, k, i)] += Fp::ONE;
            accepted(&c, &inst, &gens, bad)
        };
        // An absorbed statement value (the chain read), a node's unused
        // predecessor lane (the node read), an insertion value (the leaf
        // reads), the root equality's copy of r1.
        assert!(
            !tamper(p.input, P_A, own.statement[40]),
            "changed absorbed value refused"
        );
        let node = own.statement.len() + 1 + 5;
        assert!(
            !tamper(p.input, P_J1, node),
            "changed node predecessor lane refused"
        );
        assert!(
            !tamper(own.insertion_values.unwrap(), IV_K, 1),
            "changed insertion value refused"
        );
        assert!(
            !tamper(own.roots.unwrap(), 0, 0),
            "changed root copy refused"
        );
        // A comparison's carry, and its b (with b's own limbs kept).
        assert!(
            !tamper(own.comparisons, 2, 1),
            "changed comparison carry refused"
        );
        assert!(
            !tamper(own.comparisons, 1, 2),
            "changed comparison operand refused"
        );
        // A byte encoding's carry, and one limb chunk of its p - 1 - X.
        let bytes = own.bytes.expect("Receive re-encodes the Payment digest");
        assert!(!tamper(bytes, 33, 0), "changed byte-encoding carry refused");
        assert!(!tamper(bytes, 40, 3), "changed canonicity chunk refused");
    }

    #[test]
    fn linked_binding_range_checks_every_shared_limb() {
        use crate::uniform::Src;

        let values = [0, 1u128 << 127, u128::MAX];
        let mut w = Wiring::default();
        let gfam = w.family(0, 1);
        let shared = p_binding(&mut w, gfam, &binding_mu(&values), &values);
        let a = &w.arrays[shared];
        let range = w
            .tables
            .iter()
            .find(|(_, id)| *id == nonnative::RANGE_TABLE)
            .expect("fixed range table")
            .0;
        let table = &w.arrays[range];
        assert!(table.fixed && !w.link.arrays.contains(&shared));
        assert_eq!(
            table.values,
            vec![(0..2048).map(Fp::from).collect::<Vec<_>>()]
        );

        // Evaluate the actual first-phase recomposition rows and fixed-table queries.
        // Width declarations alone cannot reject an out-of-range field element.
        let check = |r: usize, cells: &[Fp]| {
            let eval = |lin: &Lin<Fp>| -> Fp {
                lin.iter()
                    .map(|term| {
                        let cell = match &term.src {
                            Src::One => Fp::ONE,
                            Src::Own(k) => cells[*k],
                            src => panic!("unexpected shared-limb source {src:?}"),
                        };
                        cell * term.coef[r]
                    })
                    .sum()
            };
            let recomposes = a.rows.iter().all(|[x, y, z]| eval(x) * eval(y) == eval(z));
            let in_table = a.lookups.iter().all(|(id, tuple)| {
                assert_eq!((*id, tuple.len()), (nonnative::RANGE_TABLE, 1));
                table.values[0].contains(&eval(&tuple[0]))
            });
            (recomposes, in_table)
        };
        for (r, value) in values.into_iter().enumerate() {
            let mut cells: Vec<_> = a.values.iter().map(|column| column[r]).collect();
            assert_eq!(cells[0], Fp::from_u128(value));
            assert_eq!(check(r, &cells), (true, true));
            cells[0] += Fp::ONE;
            assert_eq!(check(r, &cells), (false, true));

            // Eleven full 11-bit chunks and one 7-bit chunk. With exact recomposition,
            // the first value outside each chunk's range must fail a lookup. For the
            // last chunk this is the integer 2^128, one above the largest shared limb.
            for (j, width) in [11u64; 11].into_iter().chain([7]).enumerate() {
                cells.fill(Fp::ZERO);
                cells[j + 1] = Fp::from(1u64 << width);
                cells[0] = Fp::from(2).pow_vartime([j as u64 * 11 + width]);
                assert_eq!(check(r, &cells), (true, false), "chunk {j}, instance {r}");
            }
        }

        // S reads each matching first-phase cell in its link-phase Horner step.
        let mut s = Wiring::default();
        let gfam = s.family(0, 1);
        let shared_s = native_binding(&mut s, gfam, Fq::ONE, &values);
        let (ends, _) = s.link.binding.as_ref().unwrap();
        let [(acc, 0, last)] = ends.as_slice() else {
            panic!("S binding endpoint")
        };
        assert_eq!(*last, values.len() - 1);
        assert!(s.link.arrays.contains(acc) && !s.link.arrays.contains(&shared_s));
        let step = &s.arrays[*acc].rows[0][2];
        assert!(step.iter().any(|term| matches!(&term.src,
            Src::Link { array, cell: 0, map } if *array == shared_s
                && (0..values.len()).all(|i| map[i] == Some(i) && term.coef[i] == -Fq::ONE)
        )));
    }

    /// The pair's binding chains in the link phase, P's non-native (with the
    /// link range table and the word gadgets) and S's native, over the same
    /// shared values and mu, linked as the runner links them (P's first
    /// phase gives d, S squeezes rho and ends at R, P proves again with rho
    /// and R): both verify and R is the native rlc. Refused: a pair whose
    /// chains differ (S's mu or one shared value changed), a changed R on
    /// either side, a changed rho.
    #[test]
    fn pair_binding_chains_link_and_refuse() {
        use crate::spartan::{Link, prove_linked_circuit, verify_linked_circuit};
        use crate::verifier::Fq;
        use iroha_pasta::Ep as Pallas;
        let (_, _, mut values) = nonnative::sample_binding(20);
        values[..3].copy_from_slice(&[0, 1u128 << 127, u128::MAX]);
        let mu = binding_mu(&values);
        let fq = |x: &BigUint| Option::<Fq>::from(Fq::from_repr(nonnative::fq_bytes(x))).unwrap();
        let p_of = |values: &[u128], mu: &BigUint| {
            let mut w = Wiring::<Fp>::default();
            let gfam = w.family(0, 1);
            p_binding(&mut w, gfam, mu, values);
            let (arrays, pi, counts, tables, copies) = w.finish();
            UniformCircuit::build_with_copies(
                "binding-p",
                arrays,
                pi,
                counts,
                tables,
                copies,
                12,
                4,
                b"binding p",
            )
        };
        let s_of = |values: &[u128], mu: Fq| {
            let mut w = Wiring::<Fq>::default();
            let gfam = w.family(0, 1);
            native_binding(&mut w, gfam, mu, values);
            let (arrays, pi, counts, tables, copies) = w.finish();
            UniformCircuit::build_with_copies(
                "binding-s",
                arrays,
                pi,
                counts,
                tables,
                copies,
                10,
                4,
                b"binding s",
            )
        };
        let (cp, ip, wp) = p_of(&values, &mu);
        assert!(cp.link_phase_rows() > 0, "P has a link phase");
        let gp = crate::ipa::Gens::<Vesta>::new(cp.shape.cols());
        let rlc = |rho: &[u8; 32]| crate::verifier::rlc_value(rho, Fq::ZERO, &[]).to_repr();
        // One linked pair: P's first pass (d), S, P again. Verdicts: S and P
        // as linked, then S with another R, P with another R, P with
        // another rho.
        let pair = |cs: &UniformCircuit<Fq>, is: &Instance<Fq>, ws: &Witness<Fq>| {
            let gs = crate::ipa::Gens::<Pallas>::new(cs.shape.cols());
            let rng_p = SpikeRng::new(b"binding pair p");
            let (_, d, _) = prove_linked_circuit(
                &cp.shape,
                &gp,
                &ip,
                &wp,
                &mut rng_p.clone(),
                &Link::First {
                    rho: [0; 32],
                    r: [0; 32],
                },
                &cp,
            );
            let (ps, rho, r) = prove_linked_circuit(
                &cs.shape,
                &gs,
                is,
                ws,
                &mut SpikeRng::new(b"binding pair s"),
                &Link::Second { d, rlc: &rlc },
                cs,
            );
            let (pp, d2, _) = prove_linked_circuit(
                &cp.shape,
                &gp,
                &ip,
                &wp,
                &mut rng_p.clone(),
                &Link::First { rho, r },
                &cp,
            );
            assert_eq!(d, d2, "same first phase, same d");
            let verify_s = |r2: [u8; 32]| {
                let fixed = move |_: &[u8; 32]| r2;
                verify_linked_circuit(
                    &cs.shape,
                    &gs,
                    is,
                    &ps.to_bytes(),
                    &Link::Second { d, rlc: &fixed },
                    cs,
                )
                .is_ok_and(|x| x == rho)
            };
            let verify_p = |rho2: [u8; 32], r2: [u8; 32]| {
                verify_linked_circuit(
                    &cp.shape,
                    &gp,
                    &ip,
                    &pp.to_bytes(),
                    &Link::First { rho: rho2, r: r2 },
                    &cp,
                )
                .is_ok_and(|x| x == d)
            };
            let flip = |mut x: [u8; 32]| {
                x[0] ^= 1;
                x
            };
            (
                rho,
                r,
                [
                    verify_s(r),
                    verify_p(rho, r),
                    verify_s(flip(r)),
                    verify_p(rho, flip(r)),
                    verify_p(flip(rho), r),
                ],
            )
        };
        let (cs, is, ws) = s_of(&values, fq(&mu));
        let (rho, r, v) = pair(&cs, &is, &ws);
        assert_eq!(
            v,
            [true, true, false, false, false],
            "the honest pair verifies; another R (S, P) or rho (P) is refused"
        );
        assert_eq!(
            r,
            crate::verifier::rlc_value(&rho, fq(&mu), &values).to_repr(),
            "R is the masked rlc of the shared values"
        );
        // S's chain over another mu, or another shared value: S ends at its
        // own R, which P's chain does not reach.
        let (cs, is, ws) = s_of(&values, fq(&mu) + Fq::ONE);
        let (_, _, v) = pair(&cs, &is, &ws);
        assert_eq!(v[..2], [true, false], "S with another mu: P refuses");
        let mut other = values.clone();
        other[2] -= 1;
        let (cs, is, ws) = s_of(&other, fq(&mu));
        let (_, _, v) = pair(&cs, &is, &ws);
        assert_eq!(v[..2], [true, false], "S over another value: P refuses");
    }

    /// Whether adding one to each cell `(array, cell, instance)` breaks a row
    /// of `c` (at random second-phase challenges, the link phase filled at a
    /// fixed rho, the honest late io). Panics if the honest witness does.
    fn breaks<S: Scalar>(
        c: &UniformCircuit<S>,
        inst: &Instance<S>,
        wit: &Witness<S>,
        cells: &[(usize, usize, usize)],
    ) -> Vec<bool> {
        let mut rng = SpikeRng::new(b"bootstrap breaks");
        let ch: Vec<S> = (0..c.phase2_challenges()).map(|_| rng.scalar()).collect();
        let mut w = wit.w.clone();
        let mut rho = [0u8; 32];
        rho[..16].copy_from_slice(&0x0f1e_2d3c_4b5a_6978_8796_a5b4_c3d2_e1f0_u128.to_le_bytes());
        c.fill_link(&rho, &mut w);
        let r = c.binding_r(&w).unwrap_or([0; 32]);
        let link_io = c.link_io(&rho, &r);
        let rel = c.instantiate(&c.shape, &ch, Some(&mut w));
        let io = crate::spartan::io_with_late(
            &crate::r1cs::io_with_link(&inst.io, &link_io),
            &c.late_slots(),
            &c.late_values(&w),
        );
        let fails = |w: Vec<S>| {
            let z = crate::r1cs::z_vector(&c.shape, &Instance { io: io.clone() }, &Witness { w });
            let (az, bz, cz) = rel.abc(&c.shape, &z);
            (0..1usize << c.shape.sx).any(|x| az[x] * bz[x] != cz[x])
        };
        assert!(!fails(w.clone()), "{}: the honest witness holds", c.label);
        cells
            .iter()
            .map(|&(a, k, i)| {
                let mut b = w.clone();
                b[c.cell_index(a, k, i)] += S::ONE;
                fails(b)
            })
            .collect()
    }

    /// A Bootstrap pair, the chain's first link: P-boot (its own relation,
    /// its kind bits, the binding, the empty claim as late io) and S-boot
    /// prove linked and verify; each proof's late io is its side's empty
    /// claim, which holds; a changed kind bit, empty-claim selector bit or
    /// value breaks a row.
    #[test]
    fn bootstrap_pair_carries_the_empty_claim() {
        use crate::spartan::{Link, prove_linked_circuit, verify_linked_circuit};
        use crate::verifier::Fq;
        use iroha_pasta::Ep as Pallas;
        let specs = toy_specs();
        let (dp, ds) = FP_DIMS;
        let gens = PairGens {
            p: crate::ipa::Gens::<Vesta>::new(1 << 14),
            s: crate::ipa::Gens::<Pallas>::new(16),
            defer_p: crate::deferral::MatPoly::with_min(
                [
                    toy_kind(specs[0].0),
                    toy_kind(specs[1].0),
                    toy_kind(specs[0].0),
                ],
                dp.0,
                dp.1,
            ),
            defer_s: crate::deferral::MatPoly::with_min(
                [
                    toy_kind(specs[0].1),
                    toy_kind(specs[1].1),
                    toy_kind(specs[0].1),
                ],
                ds.0,
                ds.1,
            ),
            keys_p: None,
            keys_s: None,
        };
        let (w, bp) = p_boot(&gens, &WalletKey::stand_in());
        assert!(
            bp.own.is_none(),
            "Bootstrap uses exact state constraints, not the census relation"
        );
        let (arrays, pi, counts, tables, copies) = w.finish();
        let (cp, ip, wp) = UniformCircuit::build_with_copies(
            "boot-p", arrays, pi, counts, tables, copies, 14, 64, b"boot p",
        );
        let (w, bs) = s_boot(&gens);
        let (arrays, pi, counts, tables, copies) = w.finish();
        let (cs, is, ws) = UniformCircuit::build_with_copies(
            "boot-s", arrays, pi, counts, tables, copies, 10, 64, b"boot s",
        );
        let (gp, gs) = (
            crate::ipa::Gens::<Vesta>::new(cp.shape.cols()),
            crate::ipa::Gens::<Pallas>::new(cs.shape.cols()),
        );
        let rlc = |rho: &[u8; 32]| crate::verifier::rlc_value(rho, Fq::ZERO, &[]).to_repr();
        let rng_p = SpikeRng::new(b"boot pair p");
        let (_, d, _) = prove_linked_circuit(
            &cp.shape,
            &gp,
            &ip,
            &wp,
            &mut rng_p.clone(),
            &Link::First {
                rho: [0; 32],
                r: [0; 32],
            },
            &cp,
        );
        let (ps, rho, r) = prove_linked_circuit(
            &cs.shape,
            &gs,
            &is,
            &ws,
            &mut SpikeRng::new(b"boot pair s"),
            &Link::Second { d, rlc: &rlc },
            &cs,
        );
        let (pp, d2, _) = prove_linked_circuit(
            &cp.shape,
            &gp,
            &ip,
            &wp,
            &mut rng_p.clone(),
            &Link::First { rho, r },
            &cp,
        );
        assert_eq!(d, d2, "same first phase, same d");
        let fixed = move |_: &[u8; 32]| r;
        assert!(
            verify_linked_circuit(
                &cs.shape,
                &gs,
                &is,
                &ps.to_bytes(),
                &Link::Second { d, rlc: &fixed },
                &cs,
            )
            .is_ok_and(|x| x == rho),
            "S-boot verifies"
        );
        assert!(
            verify_linked_circuit(
                &cp.shape,
                &gp,
                &ip,
                &pp.to_bytes(),
                &Link::First { rho, r },
                &cp,
            )
            .is_ok_and(|x| x == d),
            "P-boot verifies"
        );
        // Late io: the accumulator claim (n point coordinates and the value),
        // then the exact empty generator claim (g[0]'s four coordinate limbs
        // and an all-zero u).
        fn empty_generator_claim<C: iroha_pasta::PastaCurve>(
            gens: &crate::ipa::Gens<C>,
        ) -> Vec<crate::ipa::F<C>> {
            use iroha_pasta::PastaAffine;
            let (x, y) = Option::from(gens.g[0].coordinates()).expect("g[0] is finite");
            let (x, y): (C::Base, C::Base) = (x, y);
            let (x, y) = (x.to_repr(), y.to_repr());
            let mut v: Vec<crate::ipa::F<C>> = [&x[..16], &x[16..], &y[..16], &y[16..]]
                .into_iter()
                .map(|h| crate::ipa::F::<C>::from_u128(u128::from_le_bytes(h.try_into().unwrap())))
                .collect();
            v.resize(4 + gens.g.len().ilog2() as usize, crate::ipa::F::<C>::ZERO);
            v
        }
        let (np, ns) = (gens.defer_p.n(), gens.defer_s.n());
        let (ap, as_) = (
            crate::deferral::claim_of(&pp.late[..=np]),
            crate::deferral::claim_of(&ps.late[..=ns]),
        );
        assert_eq!(ap, gens.defer_p.empty_claim(), "P-boot's accumulator");
        assert_eq!(as_, gens.defer_s.empty_claim(), "S-boot's accumulator");
        assert_eq!(
            pp.late[np + 1..],
            empty_generator_claim(&gens.p)[..],
            "P-boot's empty generator claim"
        );
        assert_eq!(
            ps.late[ns + 1..],
            empty_generator_claim(&gens.s)[..],
            "S-boot's empty generator claim"
        );
        assert!(
            gens.defer_p.eval(&ap.point) == ap.value && gens.defer_s.eval(&as_.point) == as_.value,
            "the empty claims hold"
        );
        assert_eq!(
            &ip.io[KIND_IO..KIND_IO + 2],
            &[Fp::ZERO, Fp::ONE],
            "P-boot's kind bits (0, 1) are public io"
        );
        assert_eq!(
            &is.io[KIND_IO..KIND_IO + 2],
            &[Fq::ZERO, Fq::ONE],
            "S-boot's kind bits (0, 1) are public io"
        );
        let (n_p, n_s) = (gens.defer_p.n(), gens.defer_s.n());
        let pb = breaks(
            &cp,
            &ip,
            &wp,
            &[
                (bp.kind_pin, 0, 0),
                (bp.kind_pin, 0, 1),
                (bp.empty, 0, 0),
                (bp.empty, 0, n_p - 1),
                (bp.empty, 0, n_p),
            ],
        );
        let sb = breaks(
            &cs,
            &is,
            &ws,
            &[
                (bs.kind_pin, 0, 0),
                (bs.kind_pin, 0, 1),
                (bs.empty, 0, 0),
                (bs.empty, 0, n_s - 1),
                (bs.empty, 0, n_s),
            ],
        );
        assert!(
            pb.iter().chain(&sb).all(|b| *b),
            "kind bits and the empty claim are pinned: P {pb:?}, S {sb:?}"
        );
    }

    /// The wallet row: the key's comb tables in the first fixed row at their
    /// canonical columns, its unblinded commitment the issuer's
    /// (`wallet_table_commitment`), which the verifier takes from the
    /// instance's io. A proof verifies under its own wallet's commitment and
    /// is refused under another's.
    #[test]
    fn wallet_row_commits_to_the_certified_tables() {
        let (key_a, key_b) = (
            WalletKey::labelled("wallet-row-a"),
            WalletKey::labelled("wallet-row-b"),
        );
        let gens = crate::ipa::Gens::<Vesta>::new(1 << 14);
        // B signs and B's tables are the wallet row; the io names `named`'s
        // commitment.
        let build = |named: &WalletKey| {
            let mut w = Wiring::<Fp>::default();
            let gfam = w.family(0, 1);
            let e_out = w.reserve();
            let e_zero = constant_entries(&mut w, gfam, "zero word", &[vec![Fp::ZERO]]);
            let mut pool = Pool::new(Fp::from(NODE_DOMAIN));
            let mut own = own_relation(
                &mut w,
                &mut pool,
                e_out,
                e_zero,
                gfam,
                &Op::SEND,
                &key_b,
                None,
            );
            let _ = table_io(&mut w, gfam, &wallet_table_commitment(&named.q, &gens));
            let table = own.comb + nonnative::A_WTABLE;
            w.wallet = Some((table, TABLE_IO));
            let mut rng = SpikeRng::new(b"wallet row pool");
            own.pool = pool.build(&mut w, e_out, &mut rng);
            let (arrays, pi, counts, tables, copies) = w.finish();
            let (c, inst, wit) = UniformCircuit::build_with_copies(
                "wallet-row",
                arrays,
                pi,
                counts,
                tables,
                copies,
                14,
                64,
                b"wallet row",
            );
            (c, inst, wit, table)
        };
        let (c, inst, wit, table) = build(&key_b);
        assert_eq!(c.wallet_rows(), 1, "one wallet row");
        let base = (c.shape.rows() - c.fixed_rows(&c.shape)) * c.shape.cols();
        for (k, i) in [(0usize, 0usize), (3, 17), (6, 511)] {
            assert_eq!(
                c.cell_index(table, k, i),
                base + k * nonnative::WALLET_ROWS + i,
                "cell {k} of table row {i} at its canonical column"
            );
        }
        let row = &wit.w[base..base + c.shape.cols()];
        assert_eq!(
            crate::spartan::row_commitment(&c.shape, &gens, row),
            wallet_table_commitment(&key_b.q, &gens),
            "the wallet row commits to the issuer's commitment"
        );
        let mut prng = SpikeRng::new(b"wallet row prove");
        let (proof, _) = crate::spartan::prove_circuit(&c.shape, &gens, &inst, &wit, &mut prng, &c);
        assert!(
            crate::spartan::verify_circuit(&c.shape, &gens, &inst, &proof.to_bytes(), &c).is_ok(),
            "verified under its own wallet's commitment"
        );
        let (c2, inst2, wit2, _) = build(&key_a);
        let mut prng = SpikeRng::new(b"wallet row other");
        let (proof, _) =
            crate::spartan::prove_circuit(&c2.shape, &gens, &inst2, &wit2, &mut prng, &c2);
        assert!(
            crate::spartan::verify_circuit(&c2.shape, &gens, &inst2, &proof.to_bytes(), &c2)
                .is_err(),
            "refused under another wallet's commitment"
        );
    }

    /// Send's own relation at the census's counts, built at Receive's layout
    /// (padded rows, and fixed rows padded when Send's constants need fewer):
    /// it proves and verifies, and a changed absorbed value is refused.
    #[test]
    fn send_own_relation_proves_at_receives_layout() {
        let (w, own) = own_circuit_of(&Op::SEND);
        assert_eq!(
            own.pool.perms,
            Op::SEND.statement_perms + (6 + 4 * DEPTH),
            "statement sponge and one insertion"
        );
        assert!(own.bytes.is_none(), "Send re-encodes no bytes");
        let (rw, _) = own_circuit();
        let (arrays, pi, counts, tables, copies) = rw.finish();
        let (rc, _, _) = UniformCircuit::build_with_copies(
            "own-recv-layout",
            arrays,
            pi,
            counts,
            tables,
            copies,
            14,
            4,
            b"own recv layout",
        );
        let (arrays, pi, counts, tables, copies) = w.finish();
        let (c, inst, wit) = UniformCircuit::build_with_copies_at(
            "own-send",
            arrays,
            pi,
            counts,
            tables,
            copies,
            14,
            4,
            b"own send",
            Some(rc.layout()),
        );
        assert_eq!(c.layout(), rc.layout(), "built at Receive's layout");
        let gens = crate::ipa::Gens::<Vesta>::new(c.shape.cols());
        let mut prng = SpikeRng::new(b"own send prove");
        let (proof, _) = crate::spartan::prove_circuit(&c.shape, &gens, &inst, &wit, &mut prng, &c);
        assert!(
            crate::spartan::verify_circuit(&c.shape, &gens, &inst, &proof.to_bytes(), &c).is_ok(),
            "honest"
        );
        let mut bad = wit.w.clone();
        bad[c.cell_index(own.pool.input, P_A, own.statement[40])] += Fp::ONE;
        assert!(
            !accepted(&c, &inst, &gens, bad),
            "changed absorbed value refused"
        );
    }
}

// ------------------------------------------------- scalar side, in a circuit

/// Where one proof's scalar side sits, and its outputs' expected values
/// (absolute array indices).
pub struct ScalarIdx<S> {
    pub side: usize,
    /// Opening stride in the scalar verifier's column-bit array.
    pub q_pad: usize,
    /// Slot instances of the slot data array (the slots are the last ones).
    pub slot_instances: usize,
    pub io: usize,
    #[cfg(test)]
    pub inputs: usize,
    pub expected: Vec<(&'static str, usize, usize, usize, S)>,
}

/// The endo value table (one per circuit): (chunk, its endoscalar share) for
/// 10-bit chunks.
pub fn endo_table<S: Scalar + ff::WithSmallOrderMulGroup<3>>(
    w: &mut Wiring<S>,
    gfam: usize,
) -> usize {
    let t = w.push(Array {
        name: "endo table",
        family: gfam,
        rho: 10,
        r_count: 1 << 10,
        fixed: true,
        lookups: Vec::new(),
        widths: vec![10, 255],
        rows: Vec::new(),
        values: vec![
            (0..1u64 << 10).map(S::from).collect(),
            (0..1usize << 10).map(endo_share::<S>).collect(),
        ],
    });
    w.tables.push((t, crate::wired::ENDO_TABLE));
    t
}

fn pw<S: PrimeField>(e: i64) -> S {
    let x = S::from(2u64).pow_vartime([e.unsigned_abs()]);
    if e >= 0 { x } else { x.invert().unwrap() }
}

/// One 10-bit chunk's share of a Halo endoscalar (wired.rs, any field).
fn endo_share<S: PrimeField + ff::WithSmallOrderMulGroup<3>>(c: usize) -> S {
    let zeta = S::ZETA;
    (0..5).fold(S::ZERO, |acc, i| {
        let (s, e) = (
            S::from(((c >> (2 * i)) & 1) as u64),
            S::from(((c >> (2 * i + 1)) & 1) as u64),
        );
        acc + pw::<S>(i as i64)
            * (s.double() - S::ONE + (zeta - S::ONE).double() * s * e + (S::ONE - zeta) * e)
    })
}

fn endo_constant<S: PrimeField + ff::WithSmallOrderMulGroup<3>>() -> S {
    pw::<S>(64) * (S::ZETA + S::ONE) + pw::<S>(60) * S::from(24u64)
}

/// One proof's scalar side (scalar.rs) placed in `w` (global family `gfam`),
/// its inputs bound to the binding chain's shared array `shared_a` (cell 0)
/// from the proof's first shared value `base`: raw challenges as they are,
/// endo challenges through endo values (chunks looked up in `ENDO_TABLE`),
/// full-width values through limb splits; kappa' and the Schnorr scalars
/// bound the same way. A paired proof's link challenge is not used here.
#[allow(clippy::too_many_arguments)]
pub fn scalar_into<C: iroha_pasta::PastaCurve>(
    w: &mut Wiring<crate::ipa::F<C>>,
    gfam: usize,
    shared_a: usize,
    base: usize,
    shape: &crate::r1cs::Shape,
    inst: &crate::r1cs::Instance<crate::ipa::F<C>>,
    proof: &crate::spartan::Proof<C>,
    claims: &[crate::ipa::Claim<C>],
    tr: &crate::verifier::Trace<C>,
    evals: &dyn Fn(
        &[crate::ipa::F<C>],
        &[crate::ipa::F<C>],
    ) -> (crate::ipa::F<C>, crate::ipa::F<C>, crate::ipa::F<C>),
) -> ScalarIdx<crate::ipa::F<C>>
where
    crate::ipa::F<C>: Scalar,
{
    use crate::ipa::F;
    use crate::scalar;
    use crate::verifier::Kind;
    type S<C> = F<C>;
    let lean = crate::fs::lean_schedule();
    let first = w.arrays.len();
    let side =
        scalar::scalar_side_with::<C>(first, gfam, shape, lean, inst, proof, claims, tr, evals);
    let (q_pad, n_s, expected) = (side.q_pad, side.slot_instances, side.expected);
    w.arrays.extend(side.arrays);
    let values = crate::verifier::shared_values(tr, proof, claims);
    let ch = &tr.challenges;
    let slots = crate::spartan::slots(shape);
    let (mo, ns, l) = (shape.outer_blocks().len(), slots.len(), shape.col_bits);
    let x_of = |s: usize| n_s - ns + s;
    let mut shared_at = Vec::with_capacity(ch.len());
    let mut at = 0;
    for (_, kind, _) in ch {
        shared_at.push(at);
        at += if *kind == Kind::Full { 2 } else { 1 };
    }
    let full_base = at;
    #[derive(Clone, Copy)]
    enum Feed {
        Raw(usize),
        Endo(usize),
        Full(usize),
    }
    let mut next = 0;
    let mut take = |want: Kind| -> usize {
        assert_eq!(ch[next].1, want, "challenge {next}'s kind");
        next += 1;
        next - 1
    };
    let mut endo_ch: Vec<usize> = Vec::new();
    let mut endo_of = |i: usize| -> Feed {
        endo_ch.push(i);
        Feed::Endo(endo_ch.len() - 1)
    };
    let p128 = pw::<S<C>>(128);
    let full = |lo: usize| -> (usize, usize, S<C>) {
        (
            lo,
            lo + 1,
            S::<C>::from_u128(values[lo]) + p128 * S::<C>::from_u128(values[lo + 1]),
        )
    };
    let mut limb_src: Vec<(usize, usize, S<C>)> = Vec::new();
    let mut slot_feed = vec![[None; scalar::T.len()]; n_s];
    let mut tau_feed = vec![[None; scalar::TAU.len()]; n_s];
    let mut glue_feed: Vec<(usize, Feed)> = Vec::new();
    let mut u_feed: Vec<Feed> = Vec::new();
    // The pair link's word comes first (right after the first phase's rows),
    // then a circuit proof's second-phase challenges.
    if tr.link.is_some() {
        let _link = take(Kind::Full);
    }
    if let Some(ct) = &tr.circuit {
        for (k, expected) in ct.phase2.iter().enumerate() {
            let source = full(shared_at[take(Kind::Full)]);
            assert_eq!(&source.2, expected, "LogUp challenge from its limbs");
            glue_feed.push((scalar::PH0 + k, Feed::Full(limb_src.len())));
            limb_src.push(source);
        }
    }
    if lean {
        let i = take(Kind::Full);
        let source = full(shared_at[i]);
        assert_eq!(source.2, tr.tau[0], "tau from its limbs");
        tau_feed[x_of(0)][shape.k - slots[0].k] = Some(Feed::Full(limb_src.len()));
        limb_src.push(source);
    } else {
        for s in 0..mo {
            for v in 0..slots[s].k {
                tau_feed[x_of(s)][shape.k - slots[s].k + v] =
                    Some(Feed::Raw(shared_at[take(Kind::Raw)]));
            }
        }
    }
    for s in 0..mo {
        for v in 0..if lean { 1 } else { slots[s].k } {
            slot_feed[x_of(s)][shape.k - slots[s].k + v] =
                Some(Feed::Raw(shared_at[take(Kind::Raw)]));
        }
    }
    for k in 0..if lean { 1 } else { 3 } {
        glue_feed.push((scalar::R1 + k, Feed::Raw(shared_at[take(Kind::Raw)])));
    }
    let mut g = 0;
    for (s, sl) in slots.iter().enumerate().skip(mo) {
        assert_eq!(sl.first, g, "inner slot order");
        let d0 = shape.k - sl.k;
        if lean && g > shape.row_bits {
            slot_feed[x_of(s)][d0] = Some(Feed::Raw(shared_at[take(Kind::Raw)]));
            g += sl.k;
            continue;
        }
        for v in 0..sl.k {
            let feed = if (1..=shape.row_bits).contains(&g) {
                endo_of(take(Kind::Endo))
            } else {
                Feed::Raw(shared_at[take(Kind::Raw)])
            };
            slot_feed[x_of(s)][d0 + v] = Some(feed);
            g += 1;
        }
    }
    glue_feed.push((scalar::ALPHA, Feed::Raw(shared_at[take(Kind::Raw)])));
    glue_feed.push((scalar::GAMMA, endo_of(take(Kind::Endo))));
    if !claims.is_empty() {
        glue_feed.push((scalar::XI, endo_of(take(Kind::Endo))));
    }
    glue_feed.push((scalar::ZETA, endo_of(take(Kind::Endo))));
    for _ in 0..l {
        u_feed.push(endo_of(take(Kind::Endo)));
    }
    let _c = take(Kind::Endo);
    assert_eq!(next, ch.len(), "every challenge placed");
    let sh = crate::verifier::shared_scalars(tr, proof);
    for (pos, cell, want) in [
        (1, scalar::V0, proof.v[0]),
        (2, scalar::V0 + 1, proof.v[1]),
        (3, scalar::V0 + 2, proof.v[2]),
        (4, scalar::KAPPA2, tr.kappa_claims),
        (5, scalar::KZ, sh.kappa_zeta),
        (6, scalar::CZ, sh.c_z1),
        (7, scalar::ZBZ, sh.z1_bf_zeta),
    ] {
        let src = full(full_base + 2 * pos);
        assert!(src.2 == want, "full scalar {pos} from its limbs");
        limb_src.push(src);
        glue_feed.push((cell, Feed::Full(limb_src.len() - 1)));
    }
    // Endo values: the chunks recompose the shared raw value; the value is
    // the constant plus the chunks' shares.
    let endo_bits: Vec<&Vec<bool>> = endo_ch.iter().map(|i| &ch[*i].0).collect();
    let ne = endo_bits.len();
    let rho_e = ne.next_power_of_two().trailing_zeros() as usize;
    let n_e = 1usize << rho_e;
    const CHUNKS: usize = 13;
    let (e_ch, e_ev, e_val) = (0usize, CHUNKS, 2 * CHUNKS);
    let mut ev = vec![vec![S::<C>::ZERO; n_e]; e_val + 1];
    for (e, bits) in endo_bits.iter().enumerate() {
        let raw: u128 = bits
            .iter()
            .enumerate()
            .fold(0, |a, (i, b)| a | ((*b as u128) << i));
        let mut val = endo_constant::<S<C>>();
        for j in 0..CHUNKS {
            let c = ((raw >> (10 * j)) & 1023) as usize;
            ev[e_ch + j][e] = S::<C>::from(c as u64);
            ev[e_ev + j][e] = endo_share(c);
            val += pw::<S<C>>((5 * j) as i64) * endo_share::<S<C>>(c);
        }
        ev[e_val][e] = val;
        assert!(
            val == crate::fs::endo_scalar::<S<C>>(bits),
            "endoscalar from its chunks"
        );
    }
    let endo_shared: Vec<Option<usize>> = (0..n_e)
        .map(|e| endo_ch.get(e).map(|i| base + shared_at[*i]))
        .collect();
    let ones_e = vec![S::<C>::ONE; n_e];
    let raw_sum = (0..CHUNKS).fold(Vec::new(), |acc, j| {
        plus(
            &acc,
            &scaled(&own(e_ch + j, n_e), pw::<S<C>>((10 * j) as i64)),
        )
    });
    let val_sum = (0..CHUNKS).fold(Vec::new(), |acc, j| {
        plus(
            &acc,
            &scaled(&own(e_ev + j, n_e), pw::<S<C>>((5 * j) as i64)),
        )
    });
    let erows = vec![
        [
            plus(
                &link(shared_a, 0, endo_shared, S::<C>::ONE),
                &scaled(&raw_sum, -S::<C>::ONE),
            ),
            constant(ones_e.clone()),
            Vec::new(),
        ],
        [
            plus(
                &plus(&own(e_val, n_e), &scaled(&val_sum, -S::<C>::ONE)),
                &constant(vec![-endo_constant::<S<C>>(); n_e]),
            ),
            constant(ones_e),
            Vec::new(),
        ],
    ];
    let elookups = (0..CHUNKS)
        .map(|j| {
            (
                crate::wired::ENDO_TABLE,
                vec![own(e_ch + j, n_e), own(e_ev + j, n_e)],
            )
        })
        .collect();
    let mut ewidths = vec![10u16; CHUNKS];
    ewidths.extend(vec![255u16; CHUNKS]);
    ewidths.push(255);
    let endo_a = w.push(Array {
        name: "endo value",
        family: gfam,
        rho: rho_e,
        r_count: ne,
        fixed: false,
        lookups: elookups,
        widths: ewidths,
        rows: erows,
        values: ev,
    });
    // Limb splits: value = lo + 2^128 hi of two shared values.
    let nl = limb_src.len();
    let rho_l = nl.next_power_of_two().trailing_zeros() as usize;
    let n_l = 1usize << rho_l;
    let mut lv = vec![vec![S::<C>::ZERO; n_l]];
    for (k, (_, _, val)) in limb_src.iter().enumerate() {
        lv[0][k] = *val;
    }
    let to_shared = |f: &dyn Fn(&(usize, usize, S<C>)) -> usize| -> Vec<Option<usize>> {
        (0..n_l)
            .map(|k| limb_src.get(k).map(|x| base + f(x)))
            .collect()
    };
    let split = plus(
        &plus(
            &own(0, n_l),
            &link(shared_a, 0, to_shared(&|s| s.0), -S::<C>::ONE),
        ),
        &link(shared_a, 0, to_shared(&|s| s.1), -p128),
    );
    let limbs_a = w.push(Array {
        name: "limb split",
        family: gfam,
        rho: rho_l,
        r_count: nl,
        fixed: false,
        lookups: Vec::new(),
        widths: vec![255],
        rows: vec![[split, constant(vec![S::<C>::ONE; n_l]), Vec::new()]],
        values: lv,
    });
    // Wiring rows: an input cell (where fed) minus its source.
    let source = |f: Feed| -> (usize, usize, usize) {
        match f {
            Feed::Raw(i) => (shared_a, 0, base + i),
            Feed::Endo(e) => (endo_a, e_val, e),
            Feed::Full(k) => (limbs_a, 0, k),
        }
    };
    let wire = |n: usize, cell: usize, feeds: &[Option<Feed>]| -> [Lin<S<C>>; 3] {
        let mask: Vec<S<C>> = feeds
            .iter()
            .map(|f| {
                if f.is_some() {
                    S::<C>::ONE
                } else {
                    S::<C>::ZERO
                }
            })
            .collect();
        let mut row: Lin<S<C>> = vec![crate::uniform::Term {
            src: crate::uniform::Src::Own(cell),
            coef: mask.into(),
        }];
        for kind in 0..3 {
            let mut src = None;
            let map: Vec<Option<usize>> = feeds
                .iter()
                .map(|f| {
                    f.filter(|f| {
                        matches!(
                            (kind, f),
                            (0, Feed::Raw(_)) | (1, Feed::Endo(_)) | (2, Feed::Full(_))
                        )
                    })
                    .map(|f| {
                        let (a, k, i) = source(f);
                        src = Some((a, k));
                        i
                    })
                })
                .collect();
            if let Some((a, k)) = src {
                row = plus(&row, &link(a, k, map, -S::<C>::ONE));
            }
        }
        [row, constant(vec![S::<C>::ONE; n]), Vec::new()]
    };
    #[cfg(test)]
    let mut inputs = 0;
    {
        let sd = &mut w.arrays[first + scalar::S_SLOT];
        for (feed, cells) in [(&slot_feed, scalar::T), (&tau_feed, scalar::TAU)] {
            for (d, &cell) in cells[..shape.k].iter().enumerate() {
                let feeds: Vec<Option<Feed>> = (0..n_s).map(|x| feed[x][d]).collect();
                if feeds.iter().any(|f| f.is_some()) {
                    #[cfg(test)]
                    {
                        inputs += feeds.iter().filter(|f| f.is_some()).count();
                    }
                    sd.rows.push(wire(n_s, cell, &feeds));
                }
            }
        }
    }
    {
        let bits = &mut w.arrays[first + scalar::S_BITS];
        let n_b = 1usize << bits.rho;
        let feeds: Vec<Option<Feed>> = (0..n_b)
            .map(|r| (r % q_pad == 0 && r / q_pad < l).then(|| u_feed[r / q_pad]))
            .collect();
        bits.rows.push(wire(n_b, scalar::U, &feeds));
        #[cfg(test)]
        {
            inputs += l;
        }
    }
    {
        let glue = &mut w.arrays[first + scalar::S_GLUE];
        for (cell, feed) in &glue_feed {
            glue.rows.push(wire(1, *cell, &[Some(*feed)]));
        }
        #[cfg(test)]
        {
            inputs += glue_feed.len();
        }
    }
    ScalarIdx {
        side: first,
        q_pad,
        slot_instances: n_s,
        io: first + scalar::S_IO,
        #[cfg(test)]
        inputs,
        expected: expected
            .into_iter()
            .map(|(n, a, k, i, v)| (n, a + first, k, i, v))
            .collect(),
    }
}

// ------------------------------------------------------- the full P-recv

/// One incoming pair, proved with its pairing link and traced.
pub struct TracedPair {
    /// Exact candidate bytes for total Receive parsing. When absent, the
    /// canonical typed proof encoding is the original.
    pub incoming_original: Option<Vec<u8>>,
    pub shape_p: crate::r1cs::Shape,
    pub inst_p: crate::r1cs::Instance<Fp>,
    pub claims_p: Vec<crate::ipa::Claim<iroha_pasta::Eq>>,
    pub proof_p: crate::spartan::Proof<iroha_pasta::Eq>,
    pub tr_p: crate::verifier::Trace<iroha_pasta::Eq>,
    pub shape_s: crate::r1cs::Shape,
    pub inst_s: crate::r1cs::Instance<crate::verifier::Fq>,
    pub claims_s: Vec<crate::ipa::Claim<iroha_pasta::Ep>>,
    pub proof_s: crate::spartan::Proof<iroha_pasta::Ep>,
    pub tr_s: crate::verifier::Trace<iroha_pasta::Ep>,
    /// The proofs' accumulated matrix claims (their last io values).
    pub acc_p: crate::deferral::Claim<Fp>,
    pub acc_s: crate::deferral::Claim<crate::verifier::Fq>,
    /// The pair's circuit kind: 0 Receive, 1 Send, 2 Bootstrap, 3 Control,
    /// 4 ArchiveSent (five-kind generations only).
    pub kind: usize,
}

#[path = "generator_integration.rs"]
mod generator_integration;
pub(crate) use generator_integration::inherited_generator_claim_from_io;
pub use generator_integration::{GeneratorFolds, inherited_generator_claim};
pub(crate) use generator_integration::{
    PRIMARY_MATRIX_MASK, SECONDARY_MATRIX_MASK, benchmark_matrix_fold_mask,
};
#[path = "incoming_codec.rs"]
mod incoming_codec;

/// The public io indices of a circuit's kind bits (`deferral::kind_bits`):
/// c0 at `KIND_IO` (1 for Send) and c1 at `KIND_IO + 1` (1 for Bootstrap);
/// Receive is (0, 0).
pub const KIND_IO: usize = 60;
pub const RECEIVE: usize = 0;
pub const SEND: usize = 1;
/// The chain's first link: no predecessor slot, the empty claim as its
/// accumulator (`p_boot`, `s_boot`).
pub const BOOTSTRAP: usize = 2;
/// One program for Load, RefreshTimeAnchor and Unload, selected by ordinary IO.
pub const CONTROL: usize = 3;
/// A later generation's fifth program, ArchiveSent, at selector corner
/// `(c0, c1, c2) = (0, 0, 1)`. The signed four-kind v4 generation has no
/// such program, and no ordinary mode word selects it.
pub const ARCHIVE_SENT: usize = crate::deferral::ARCHIVE_SENT_KIND;
/// The public io index of the third selector bit `c2` in a five-kind
/// generation: an ordinary input every four-kind profile leaves zero
/// (outside the head, context, lineage, table, kind and mode blocks).
pub const KIND_C2_IO: usize = 55;
const _: () = assert!(
    KIND_C2_IO >= crate::bootstrap_context::LINEAGE_IO + 8 && KIND_C2_IO < TABLE_IO,
    "c2 sits in the unused ordinary inputs between the lineage and table blocks"
);

/// Generators of the two proof shapes (P: Vesta 2^14, S: Pallas 2^13).
pub struct PairGens {
    pub p: crate::ipa::Gens<iroha_pasta::Eq>,
    pub s: crate::ipa::Gens<iroha_pasta::Ep>,
    /// The combined matrix polynomials of the P kinds (P-recv, P-send,
    /// P-boot) and the S kinds (S-recv, S-send, S-boot) the accumulators are
    /// claims on.
    pub defer_p: crate::deferral::MatPoly<Fp>,
    pub defer_s: crate::deferral::MatPoly<crate::verifier::Fq>,
    /// The kinds' keys (their circuits' fixed-row commitments: Receive,
    /// Send, Bootstrap, then Control and ArchiveSent when installed), per
    /// side, when all are uniform circuits of one layout: then the
    /// predecessor slot takes a proof of any kind, its kind bits read from
    /// the proof's io (`KIND_IO`, and `KIND_C2_IO` with five kinds).
    pub keys_p: Option<Vec<Vec<crate::ipa::Aff<iroha_pasta::Eq>>>>,
    pub keys_s: Option<Vec<Vec<crate::ipa::Aff<iroha_pasta::Ep>>>>,
}

/// Ordinary fixed-row commitments ordered by curve. Wallet rows come from the instance.
pub(crate) type FixedRowKeys<'a> = (
    &'a [crate::ipa::Aff<iroha_pasta::Eq>],
    &'a [crate::ipa::Aff<iroha_pasta::Ep>],
);

impl PairGens {
    pub(crate) fn fixed_row_keys(&self, kind: usize) -> Option<FixedRowKeys<'_>> {
        Some((
            self.keys_p.as_ref()?.get(kind)?.as_slice(),
            self.keys_s.as_ref()?.get(kind)?.as_slice(),
        ))
    }
}

/// Which kinds a verifier slot admits, and so where its kind bits come from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KindSet {
    /// One kind, a program constant: the bits are constants and the key is
    /// the slot's own circuit's.
    Fixed,
    /// Every installed kind: the bits are the verified proof's io values and
    /// select among all installed keys.
    Any,
    /// Exactly the signed Receive and Send programs (Λ_archive's receiver
    /// head): the bits are the verified proof's io values, all bits above c0 are zero,
    /// and c0 selects between those two programs' keys, on both curves.
    ReceiveOrSend,
}

impl KindSet {
    /// Whether the slot reads its kind bits from the verified proof's io.
    fn from_io(self) -> bool {
        self != Self::Fixed
    }

    fn append_domain_rows<S: Scalar>(
        self,
        rows: &mut Vec<[Lin<S>; 3]>,
        installed: usize,
        words: &[Lin<S>],
    ) {
        rows.extend(crate::deferral::reserved_corner_rows(installed, words));
        if self == Self::ReceiveOrSend {
            for higher_bit in &words[1..] {
                rows.push([higher_bit.clone(), constant(vec![S::ONE]), Vec::new()]);
            }
        }
    }
}

/// How a verifier slot takes its proof's kind: (the proof's kind, the kinds
/// it admits).
type SlotKind = (usize, KindSet);

/// The slots of a circuit over `pairs`: the predecessor (slot 0) takes any
/// kind when `gens` has the installed kinds' keys; Receive's second slot is
/// the payer's Send, a program constant. Λ_archive's (`archive`) second slot
/// is the receiver's authenticated folded head, a Receive or a later Send:
/// its kind is read from its verified io, never a program constant, so one
/// program verifies both receiver forms.
fn slot_kinds(gens: &PairGens, pairs: &[TracedPair], archive: bool) -> Vec<SlotKind> {
    let any = gens.keys_p.is_some() && gens.keys_s.is_some();
    assert!(
        !archive || any,
        "Λ_archive's receiver slot selects the signed Receive or Send keys"
    );
    pairs
        .iter()
        .enumerate()
        .map(|(i, pr)| match i {
            0 if any => (pr.kind, KindSet::Any),
            0 => (pr.kind, KindSet::Fixed),
            _ if archive => {
                assert!(
                    pr.kind == RECEIVE || pr.kind == SEND,
                    "the receiver head is a signed Receive or Send"
                );
                (pr.kind, KindSet::ReceiveOrSend)
            }
            _ => {
                assert_eq!(pr.kind, SEND, "the payer's proof is a Send");
                (pr.kind, KindSet::Fixed)
            }
        })
        .collect()
}

/// The installed keys a slot of `set` selects among, in kind order (so the
/// selector bits index them as `KeySelect` reads them): none for a fixed
/// slot, every kind's for `Any`, and only Receive's then Send's for
/// `ReceiveOrSend`. The scalar verifier also pins every higher coordinate to zero.
fn slot_keys<C: iroha_pasta::PastaCurve>(
    keys: Option<&Vec<Vec<crate::ipa::Aff<C>>>>,
    set: KindSet,
    kind_at: usize,
) -> Option<crate::points::KeySelect<'_, C>> {
    let keys = keys?;
    let fixed: Vec<&[crate::ipa::Aff<C>]> = match set {
        KindSet::Fixed => return None,
        KindSet::Any => keys.iter().map(Vec::as_slice).collect(),
        KindSet::ReceiveOrSend => vec![keys[RECEIVE].as_slice(), keys[SEND].as_slice()],
    };
    Some(crate::points::KeySelect { fixed, kind_at })
}

/// Λ_archive's receiver slot: its S io is the exact projection of its kind
/// (`carrier::ProjectedInputs::from_authenticated_fields`, as the native verifier
/// reconstructs it): one at 0, the kind bits at `KIND_IO` (the deferred fold's io
/// rows already make them the shared bits) and zero everywhere else, including
/// Control's mode bits, which a Receive or Send head never carries. With the P io
/// bound to the public profile digest and the raw pair to the public pair digest, a
/// private substitution of the receiver's secondary io cannot change its verdict.
fn pin_receiver_secondary_projection(
    w: &mut Wiring<crate::verifier::Fq>,
    gfam: usize,
    inst: &crate::r1cs::Instance<crate::verifier::Fq>,
    io: usize,
) {
    use crate::verifier::Fq;
    assert_eq!(inst.io.len(), 64, "the projected secondary io");
    let leaves = (1usize << w.arrays[io].rho) / 2;
    let rows = (0..inst.io.len())
        .filter(|&j| j != KIND_IO && j != KIND_IO + 1)
        .map(|j| {
            let value = if j == 0 { Fq::ONE } else { Fq::ZERO };
            [
                plus(
                    &link(io, 0, vec![Some(leaves + j)], Fq::ONE),
                    &constant(vec![-value]),
                ),
                constant(vec![Fq::ONE]),
                Vec::new(),
            ]
        })
        .collect();
    w.push(Array {
        name: "Lambda_archive receiver secondary io projection",
        family: gfam,
        rho: 0,
        r_count: 1,
        fixed: false,
        lookups: Vec::new(),
        widths: vec![1],
        values: vec![vec![Fq::ZERO]],
        rows,
    });
}

/// The pairs' kind bits as shared values: c0, then c1, per pair, then c2
/// when `installed` is five (`kind_stride` words per pair).
fn kind_values(kinds: &[SlotKind], installed: usize) -> Vec<u128> {
    if installed == crate::deferral::MAX_KINDS {
        return kinds
            .iter()
            .flat_map(|k| {
                crate::deferral::kind_corner(installed, k.0)
                    .expect("an installed kind")
                    .map(u128::from)
            })
            .collect();
    }
    kinds
        .iter()
        .flat_map(|k| {
            let (b0, b1) = crate::deferral::kind_bits(k.0);
            [b0 as u128, b1 as u128]
        })
        .collect()
}

/// Shared kind words per pair: c0 and c1, and c2 with five installed kinds.
pub(crate) fn kind_stride(installed: usize) -> usize {
    if installed == crate::deferral::MAX_KINDS {
        3
    } else {
        2
    }
}

/// Pin the kind coordinates for a generation of `installed` kinds. Every program of a
/// five-kind generation also exposes and pins its third selector bit at
/// `KIND_C2_IO` (zero except for ArchiveSent), so no proof of it leaves the
/// word free. Earlier generations use the original two arrays.
pub(crate) fn kind_pin_in<S: Scalar>(
    w: &mut Wiring<S>,
    gfam: usize,
    installed: usize,
    kind: usize,
) -> (usize, usize) {
    let five = installed == crate::deferral::MAX_KINDS;
    let (b0, b1, b2) = if five {
        let [b0, b1, b2] =
            crate::deferral::kind_corner(installed, kind).expect("an installed kind");
        (b0, b1, b2)
    } else {
        let (b0, b1) = crate::deferral::kind_bits(kind);
        (b0, b1, 0)
    };
    let bits = vec![S::from(b0), S::from(b1)];
    let io = w.push(Array {
        name: "kind io",
        family: gfam,
        rho: 1,
        r_count: 2,
        fixed: false,
        lookups: Vec::new(),
        widths: vec![1],
        rows: Vec::new(),
        values: vec![bits.clone()],
    });
    w.io_arrays.push((io, KIND_IO));
    let pin = w.push(Array {
        name: "kind pin",
        family: gfam,
        rho: 1,
        r_count: 2,
        fixed: false,
        lookups: Vec::new(),
        widths: vec![1],
        rows: vec![
            [
                plus(&own(0, 2), &constant(bits.iter().map(|b| -*b).collect())),
                constant(vec![S::ONE, S::ONE]),
                Vec::new(),
            ],
            [
                plus(&own(0, 2), &link(io, 0, vec![Some(0), Some(1)], -S::ONE)),
                constant(vec![S::ONE, S::ONE]),
                Vec::new(),
            ],
        ],
        values: vec![bits],
    });
    if five {
        let c2 = S::from(b2);
        let io2 = w.push(Array {
            name: "kind c2 io",
            family: gfam,
            rho: 0,
            r_count: 1,
            fixed: false,
            lookups: Vec::new(),
            widths: vec![1],
            rows: Vec::new(),
            values: vec![vec![c2]],
        });
        w.io_arrays.push((io2, KIND_C2_IO));
        w.push(Array {
            name: "kind c2 pin",
            family: gfam,
            rho: 0,
            r_count: 1,
            fixed: false,
            lookups: Vec::new(),
            widths: vec![1],
            rows: vec![
                [
                    plus(&own(0, 1), &constant(vec![-c2])),
                    constant(vec![S::ONE]),
                    Vec::new(),
                ],
                [
                    plus(&own(0, 1), &link(io2, 0, vec![Some(0)], -S::ONE)),
                    constant(vec![S::ONE]),
                    Vec::new(),
                ],
            ],
            values: vec![vec![c2]],
        });
    }
    (io, pin)
}

/// Expose the semantic mode in ordinary IO on either side of the pair. For
/// Control the selected bits must equal the shared, first-phase link words.
/// Every other authenticated program pins both words to zero.
fn bind_mode_io<S: Scalar>(
    w: &mut Wiring<S>,
    family: usize,
    control: Option<(crate::control::Mode, usize, usize)>,
) -> usize {
    let bits = control.map_or([0, 0], |(mode, _, _)| mode.bits());
    let io = w.push(Array {
        name: "ordinary semantic mode",
        family,
        rho: 1,
        r_count: 2,
        fixed: false,
        lookups: Vec::new(),
        widths: vec![1],
        rows: Vec::new(),
        values: vec![bits.map(S::from).to_vec()],
    });
    w.io_arrays.push((io, crate::control::MODE_IO));
    let word = |i| link(io, 0, vec![Some(i)], S::ONE);
    let mut rows = Vec::new();
    for i in 0..2 {
        let mut constraint = word(i);
        if let Some((_, shared, offset)) = control {
            constraint = plus(
                &constraint,
                &link(shared, 0, vec![Some(offset + i)], -S::ONE),
            );
            rows.push([word(i), plus(&word(i), &constant(vec![-S::ONE])), vec![]]);
        }
        rows.push([constraint, constant(vec![S::ONE]), vec![]]);
    }
    if control.is_some() {
        rows.push([word(0), word(1), vec![]]);
    }
    w.push(Array {
        name: "public semantic mode bindings",
        family,
        rho: 0,
        r_count: 1,
        fixed: false,
        lookups: Vec::new(),
        widths: vec![],
        rows,
        values: vec![],
    });
    io
}

/// A toy circuit kind of the combined matrix polynomial.
fn toy_kind<S: Scalar>(shape: crate::r1cs::Shape) -> crate::deferral::Kind<S> {
    crate::deferral::Kind {
        sx: shape.sx,
        sz: shape.sz(),
        deg: (0, 0),
        eval: Box::new(move |_: &[S], rx: &[S], ry: &[S]| {
            crate::r1cs::matrix_evals(&shape, rx, ry)
        }),
        eval_many: None,
    }
}

/// A stand-in for an earlier hop's accumulator: a random point and its true
/// value.
fn sample_acc<S: Scalar>(
    poly: &crate::deferral::MatPoly<S>,
    seed: &[u8],
) -> crate::deferral::Claim<S> {
    let mut rng = SpikeRng::new(seed);
    let point: Vec<S> = (0..poly.n()).map(|_| rng.scalar()).collect();
    crate::deferral::Claim {
        value: poly.eval(&point),
        point,
    }
}

/// Receive's two incoming pairs as `real-receive` builds them: the
/// predecessor Receive (P-recv, S-recv, two inherited claims) and the payer's
/// Send (P-send, S-send, one).
pub fn receive_pairs() -> (PairGens, Vec<TracedPair>) {
    use iroha_pasta::{Ep as Pallas, Eq as Vesta};
    let specs = toy_specs();
    let (dp, ds) = FP_DIMS;
    // Three kinds from the start, so that every hop's accumulators share one
    // space (two selector bits); no toy proof is of the third kind, which
    // takes the toy Receive's shape.
    let defer_p = crate::deferral::MatPoly::with_min(
        [
            toy_kind(specs[0].0),
            toy_kind(specs[1].0),
            toy_kind(specs[0].0),
        ],
        dp.0,
        dp.1,
    );
    let defer_s = crate::deferral::MatPoly::with_min(
        [
            toy_kind(specs[0].1),
            toy_kind(specs[1].1),
            toy_kind(specs[0].1),
        ],
        ds.0,
        ds.1,
    );
    let gens = PairGens {
        p: crate::ipa::Gens::<Vesta>::new(1 << 14),
        s: crate::ipa::Gens::<Pallas>::new(1 << 13),
        defer_p,
        defer_s,
        keys_p: None,
        keys_s: None,
    };
    let out = specs
        .into_iter()
        .enumerate()
        .map(|(i, spec)| toy_pair(&gens, i, spec))
        .collect();
    (gens, out)
}

/// The accumulators' matrix dimensions (x, y) on the P and S sides, so that
/// every hop's accumulators share one space. The future research profile uses
/// P columns2^16 and S columns2^15; x/y bounds include the complete authenticated
/// Bootstrap and are asserted by next_gens. Both late claims fit reserved IO.
pub const FP_DIMS: ((usize, usize), (usize, usize)) = ((20, 22), (19, 21));

type ToySpec = (crate::r1cs::Shape, crate::r1cs::Shape, usize, &'static [u8]);

/// Receive's two incoming pairs' toy shapes: the predecessor Receive, the
/// payer's Send (P, S, inherited claims, seed).
fn toy_specs() -> [ToySpec; 2] {
    let shape = |label: &'static str, sx, row_bits, col_bits| crate::r1cs::Shape {
        label,
        sx,
        row_bits,
        col_bits,
        k: 3,
    };
    [
        (
            shape("P-recv", 19, 5, 14),
            shape("S-recv", 18, 5, 13),
            2usize,
            &b"pred-receive"[..],
        ),
        (
            shape("P-send", 19, 5, 14),
            shape("S-send", 17, 4, 13),
            1,
            &b"payer-send"[..],
        ),
    ]
}

/// Toy pair `i` (0 the predecessor Receive, 1 the payer's Send), its io
/// ending with a stand-in accumulator on `gens`' polynomials.
fn toy_pair(gens: &PairGens, i: usize, (sp, ss, inh, seed): ToySpec) -> TracedPair {
    use crate::spartan::Link;
    use crate::verifier::{PairSpec, instance, prove_pair, rlc_value, trace};
    use iroha_pasta::{Ep as Pallas, Eq as Vesta};
    // Each proof's io ends with its accumulated matrix claim (point, then
    // value). A stand-in: production carries it as io absorbed after the
    // producing proof's second-phase challenge (it depends on it); the cost
    // of binding it, the io digest's absorptions and the io fold's leaves, is
    // the same.
    let acc_p = sample_acc(&gens.defer_p, &[seed, b"/acc-p"].concat());
    let acc_s = sample_acc(&gens.defer_s, &[seed, b"/acc-s"].concat());
    let io_p = crate::census::STATEMENT_IO + inh * (2 + sp.col_bits);
    let io_s = crate::census::STATEMENT_IO + inh * (2 + ss.col_bits);
    let (mut inst_p, wit_p, claims_p) = instance::<Vesta>(
        sp,
        &gens.p,
        inh,
        io_p + acc_p.point.len() + 1,
        &[seed, b"/p"].concat(),
    );
    let (mut inst_s, wit_s, claims_s) = instance::<Pallas>(
        ss,
        &gens.s,
        inh,
        io_s + acc_s.point.len() + 1,
        &[seed, b"/s"].concat(),
    );
    for (k, v) in acc_p.point.iter().chain([&acc_p.value]).enumerate() {
        inst_p.io[io_p + k] = *v;
    }
    for (k, v) in acc_s.point.iter().chain([&acc_s.value]).enumerate() {
        inst_s.io[io_s + k] = *v;
    }
    let spec = PairSpec {
        shape_p: sp,
        gens_p: &gens.p,
        inst_p,
        wit_p,
        claims_p,
        shape_s: ss,
        gens_s: &gens.s,
        inst_s,
        wit_s,
        claims_s,
    };
    let pr = prove_pair(&spec, &[b"pair", &[i as u8][..]].concat(), &|rho| {
        rlc_value(rho, crate::verifier::Fq::from(3), &[1, 2, 3]).to_repr()
    });
    let r = pr.r;
    let fixed = move |_: &[u8; 32]| r;
    let tr_p = trace(
        &sp,
        &gens.p,
        &spec.inst_p,
        &pr.p,
        &spec.claims_p,
        &Link::First {
            rho: pr.rho,
            r: pr.r,
        },
    );
    let tr_s = trace(
        &ss,
        &gens.s,
        &spec.inst_s,
        &pr.s,
        &spec.claims_s,
        &Link::Second {
            d: pr.d,
            rlc: &fixed,
        },
    );
    assert!(tr_p.accepts && tr_s.accepts, "the pair verifies natively");
    TracedPair {
        incoming_original: None,
        shape_p: sp,
        inst_p: spec.inst_p,
        claims_p: spec.claims_p,
        proof_p: pr.p,
        tr_p,
        shape_s: ss,
        inst_s: spec.inst_s,
        claims_s: spec.claims_s,
        proof_s: pr.s,
        tr_s,
        acc_p,
        acc_s,
        kind: i,
    }
}

/// A uniform kind of the combined matrix polynomial: the circuit's compiled
/// matrix evaluation at its second-phase challenges, one point at a time or
/// batched over lanes (native q).
pub fn uniform_kind<S: Scalar>(
    c: std::sync::Arc<crate::uniform::UniformCircuit<S>>,
) -> crate::deferral::Kind<S> {
    uniform_kind_with(c, crate::uniform::UniformCircuit::evals_many)
}

/// Construct a kind with the batch evaluator for its native field.
pub(crate) fn uniform_kind_with<S: Scalar>(
    c: std::sync::Arc<crate::uniform::UniformCircuit<S>>,
    batch: fn(&crate::uniform::UniformCircuit<S>, &[(&[S], &[S], &[S])]) -> Vec<(S, S, S)>,
) -> crate::deferral::Kind<S> {
    let (sx, sz, deg) = (c.shape.sx, c.shape.sz(), c.challenge_degrees());
    let many = c.clone();
    crate::deferral::Kind {
        sx,
        sz,
        deg,
        eval: Box::new(move |ch: &[S], rx: &[S], ry: &[S]| c.evals(rx, ry, ch)),
        eval_many: Some(Box::new(move |pts: &[(&[S], &[S], &[S])]| {
            batch(&many, pts)
        })),
    }
}

/// A proved uniform pair: the circuits, their instances (early io), the
/// linked proofs and the link's words.
#[derive(Clone)]
pub struct UniformPair {
    pub cp: std::sync::Arc<crate::uniform::UniformCircuit<Fp>>,
    pub ip: crate::r1cs::Instance<Fp>,
    pub pp: crate::spartan::Proof<iroha_pasta::Eq>,
    pub cs: std::sync::Arc<crate::uniform::UniformCircuit<crate::verifier::Fq>>,
    pub is: crate::r1cs::Instance<crate::verifier::Fq>,
    pub ps: crate::spartan::Proof<iroha_pasta::Ep>,
    pub d: [u8; 32],
    pub rho: [u8; 32],
    pub r: [u8; 32],
    /// The circuits' kind (`RECEIVE` or `SEND`).
    pub kind: usize,
}

/// The next hop's generators and polynomials over a hop's uniform Receive,
/// Send and Bootstrap pairs (a missing one takes its toy kind: the toy Send,
/// or the toy Receive's shape for Bootstrap): the polynomials' kinds are the
/// pairs' circuits. With Send and Bootstrap pairs of the Receive pair's
/// layout, the gens carry the three kinds' keys, and the predecessor slot
/// takes any kind. Trace the incoming pairs with `trace_uniform` (the
/// predecessor first, then the payer's Send).
pub fn next_gens(
    recv: &UniformPair,
    send: Option<&UniformPair>,
    boot: Option<&UniformPair>,
) -> PairGens {
    next_gens_with_control(recv, send, boot, None)
}

/// Include the three-mode Control relation in the fixed recursive program. A Control
/// predecessor is selected by the fourth two-bit corner, never represented by
/// a fabricated funded Bootstrap.
pub fn next_gens_with_control(
    recv: &UniformPair,
    send: Option<&UniformPair>,
    boot: Option<&UniformPair>,
    control: Option<&UniformPair>,
) -> PairGens {
    next_gens_with_control_at(recv, send, boot, control, FP_DIMS)
}

/// A full backend fixes its accumulator dimensions independently of temporary
/// seed circuits. Every subsequent operation must fit this selected program.
pub fn next_gens_with_control_at(
    recv: &UniformPair,
    send: Option<&UniformPair>,
    boot: Option<&UniformPair>,
    control: Option<&UniformPair>,
    dimensions: ((usize, usize), (usize, usize)),
) -> PairGens {
    use iroha_pasta::{Ep as Pallas, Eq as Vesta};
    assert_eq!(recv.kind, RECEIVE, "the first pair is a Receive");
    let specs = toy_specs();
    let (dp, ds) = dimensions;
    let kinds_of = |u: Option<&UniformPair>, kind: usize, toy: usize| match u {
        Some(u) => {
            assert_eq!(u.kind, kind, "pair of kind {kind}");
            assert_eq!(
                (u.cp.shape.cols(), u.cs.shape.cols()),
                (recv.cp.shape.cols(), recv.cs.shape.cols()),
                "one generator set per side"
            );
            (uniform_kind(u.cp.clone()), uniform_kind(u.cs.clone()))
        }
        None => (toy_kind(specs[toy].0), toy_kind(specs[toy].1)),
    };
    let (send_p, send_s) = kinds_of(send, SEND, 1);
    let (boot_p, boot_s) = kinds_of(boot, BOOTSTRAP, 0);
    let mut p_kinds = vec![uniform_kind(recv.cp.clone()), send_p, boot_p];
    let mut s_kinds = vec![uniform_kind(recv.cs.clone()), send_s, boot_s];
    if let Some(control) = control {
        let (lp, ls) = kinds_of(Some(control), CONTROL, 0);
        p_kinds.push(lp);
        s_kinds.push(ls);
    }
    let defer_p = crate::deferral::MatPoly::with_min_vec(p_kinds, dp.0, dp.1);
    let defer_s = crate::deferral::MatPoly::with_min_vec(s_kinds, ds.0, ds.1);
    assert_eq!(
        (defer_p.x, defer_p.y, defer_s.x, defer_s.y),
        (dp.0, dp.1, ds.0, ds.1),
        "the uniform pairs have the accumulators' dimensions"
    );
    let (p, s) = (
        crate::ipa::Gens::<Vesta>::new(recv.cp.shape.cols()),
        crate::ipa::Gens::<Pallas>::new(recv.cs.shape.cols()),
    );
    // The three kinds' keys when their circuits share a layout (and io
    // length): the predecessor slot then takes any kind.
    let same = |t: &UniformPair| {
        t.cp.layout() == recv.cp.layout()
            && t.cs.layout() == recv.cs.layout()
            && (t.cp.io_len, t.cs.io_len) == (recv.cp.io_len, recv.cs.io_len)
    };
    let (keys_p, keys_s) = match (send, boot) {
        (Some(t), Some(b)) if same(t) && same(b) && control.is_none_or(same) => {
            let key = |c: &crate::uniform::UniformCircuit<Fp>| {
                crate::spartan::fixed_commitments(&c.shape, &p, c)
            };
            let key_s = |c: &crate::uniform::UniformCircuit<crate::verifier::Fq>| {
                crate::spartan::fixed_commitments(&c.shape, &s, c)
            };
            let mut kp = vec![key(&recv.cp), key(&t.cp), key(&b.cp)];
            let mut ks = vec![key_s(&recv.cs), key_s(&t.cs), key_s(&b.cs)];
            if let Some(control) = control {
                kp.push(key(&control.cp));
                ks.push(key_s(&control.cs));
            }
            (Some(kp), Some(ks))
        }
        _ => (None, None),
    };
    PairGens {
        p,
        s,
        defer_p,
        defer_s,
        keys_p,
        keys_s,
    }
}

/// Construct the compiler's next matrix polynomials and verification keys from
/// exact public programs. Seed tapes only size the next recursive pass.
#[cfg(test)]
pub(crate) fn next_gens_with_archive_programs_at(
    recv: &UniformPair,
    send: &UniformPair,
    boot: &UniformPair,
    control: &UniformPair,
    archive_p: &std::sync::Arc<crate::uniform::UniformCircuit<Fp>>,
    archive_s: &std::sync::Arc<crate::uniform::UniformCircuit<Fq>>,
    dimensions: ((usize, usize), (usize, usize)),
) -> PairGens {
    for (kind, p, s) in [
        (SEND, &send.cp, &send.cs),
        (BOOTSTRAP, &boot.cp, &boot.cs),
        (CONTROL, &control.cp, &control.cs),
        (ARCHIVE_SENT, archive_p, archive_s),
    ] {
        assert!(
            p.layout() == recv.cp.layout()
                && s.layout() == recv.cs.layout()
                && (p.io_len, s.io_len) == (recv.cp.io_len, recv.cs.io_len)
                && (p.shape.cols(), s.shape.cols()) == (recv.cp.shape.cols(), recv.cs.shape.cols()),
            "kind {kind} shares the common layout, io length and generators"
        );
    }
    let mut gens =
        next_gens_with_control_at(recv, Some(send), Some(boot), Some(control), dimensions);
    let (dp, ds) = dimensions;
    let mut p_kinds = std::mem::take(&mut gens.defer_p.kinds);
    let mut s_kinds = std::mem::take(&mut gens.defer_s.kinds);
    p_kinds.push(uniform_kind(archive_p.clone()));
    s_kinds.push(uniform_kind(archive_s.clone()));
    gens.defer_p = crate::deferral::MatPoly::with_min_vec(p_kinds, dp.0, dp.1);
    gens.defer_s = crate::deferral::MatPoly::with_min_vec(s_kinds, ds.0, ds.1);
    assert_eq!(
        (
            gens.defer_p.x,
            gens.defer_p.y,
            gens.defer_s.x,
            gens.defer_s.y
        ),
        (dp.0, dp.1, ds.0, ds.1),
        "ArchiveSent has the accumulators' dimensions"
    );
    let key_p = crate::spartan::fixed_commitments(&archive_p.shape, &gens.p, archive_p.as_ref());
    let key_s = crate::spartan::fixed_commitments(&archive_s.shape, &gens.s, archive_s.as_ref());
    gens.keys_p
        .as_mut()
        .expect("the four kinds' keys")
        .push(key_p);
    gens.keys_s
        .as_mut()
        .expect("the four kinds' keys")
        .push(key_s);
    gens
}

/// A proved uniform pair traced as circuit proofs on `gens`' generators (its
/// accumulators are its late io).
pub fn trace_uniform(u: UniformPair, gens: &PairGens) -> TracedPair {
    trace_with_fixed_keys(u, gens, None, None).expect("valid fixed rows for the uniform pair")
}

/// Witness construction for the total Receive relation. The candidate has
/// already passed bounded framing; canonical decoding can select the unique
/// dummy proof. The circuit derives and authenticates that selection itself.
pub fn trace_incoming_candidate(u: UniformPair, gens: &PairGens, original: Vec<u8>) -> TracedPair {
    trace_with_fixed_keys(u, gens, Some(original), None)
        .expect("valid fixed rows for the candidate")
}

/// Trace with ordinary row keys only when the caller has matched the pair's programs.
pub(crate) fn trace_with_fixed_keys(
    u: UniformPair,
    gens: &PairGens,
    incoming_original: Option<Vec<u8>>,
    keys: Option<FixedRowKeys<'_>>,
) -> Result<TracedPair, String> {
    use crate::spartan::{Link, fixed_for_instance};
    use crate::verifier::trace_circuit;
    let fixed_p = fixed_for_instance(
        &u.cp.shape,
        &gens.p,
        u.cp.as_ref(),
        &u.ip.io,
        keys.map(|k| k.0),
    )?;
    let fixed_s = fixed_for_instance(
        &u.cs.shape,
        &gens.s,
        u.cs.as_ref(),
        &u.is.io,
        keys.map(|k| k.1),
    )?;
    let r = u.r;
    let rlc = move |_: &[u8; 32]| r;
    let tr_p = trace_circuit(
        &u.cp.shape,
        &gens.p,
        &u.ip,
        &u.pp,
        &[],
        &Link::First { rho: u.rho, r: u.r },
        u.cp.as_ref(),
        &fixed_p,
    );
    let tr_s = trace_circuit(
        &u.cs.shape,
        &gens.s,
        &u.is,
        &u.ps,
        &[],
        &Link::Second { d: u.d, rlc: &rlc },
        u.cs.as_ref(),
        &fixed_s,
    );
    assert!(
        incoming_original.is_some() || (tr_p.accepts && tr_s.accepts),
        "the uniform pair's traces accept"
    );
    Ok(TracedPair {
        incoming_original,
        shape_p: u.cp.shape,
        acc_p: crate::deferral::claim_of(&u.pp.late[..gens.defer_p.n() + 1]),
        inst_p: u.ip,
        claims_p: Vec::new(),
        proof_p: u.pp,
        tr_p,
        shape_s: u.cs.shape,
        acc_s: crate::deferral::claim_of(&u.ps.late[..gens.defer_s.n() + 1]),
        inst_s: u.is,
        claims_s: Vec::new(),
        proof_s: u.ps,
        tr_s,
        kind: u.kind,
    })
}

/// Where P-recv's parts sit.
pub struct PRecvIdx {
    /// Census-only benchmark relation. Monetary entry points never populate it.
    pub own: Option<OwnIdx>,
    pub points: crate::points::PointsIdx,
    pub scalars: Vec<ScalarIdx<Fp>>,
    pub shared: usize,
    pub values: usize,
    /// Pair i's kind coordinates begin at `kind_at + kind_stride(installed) * i`.
    pub kind_at: usize,
    /// Per pair, the shared index of its P proof's table commitment's four
    /// limbs (when its circuit has a wallet row).
    pub tables: Vec<Option<usize>>,
    pub defer: DeferIdx<Fp>,
}

/// Exact monetary witnesses; this selection is part of the circuit program.
pub enum OperationWitness<'a> {
    Send(&'a crate::send::Witness),
    Control {
        /// Installed scheme root, a constant in the Control program.
        root: &'a p256::Point,
        witness: &'a crate::control::Witness,
    },
    Receive(&'a crate::receive::Witness),
    /// Λ_archive's primary relation, built through [`p_archive_operation`].
    /// A five-kind matrix polynomial pins the ArchiveSent selector.
    ArchiveSent(&'a dyn ArchiveRelation),
}

/// The ArchiveSent successor relation inside Λ_archive's primary circuit. It reads the
/// payer only through the hard verified predecessor slot, the receiver only through the
/// total verifier's [`ArchiveIncoming`], and the absence of a required correction only
/// through the verifier-owned conjunction of the four deferred accumulator decisions
/// (`correction_conjunction`). It owns its own public outputs.
pub(crate) trait ArchiveRelation {
    fn append(
        &self,
        w: &mut Wiring<Fp>,
        family: usize,
        predecessor: &VerifiedPredecessor,
        incoming: &ArchiveIncoming<'_>,
    ) -> Result<(), &'static str>;
}

/// Λ_archive's total receiver slot as its relation reads it, every port owned by this
/// circuit's verifier: the derived facts of the verified head (its io leaves, including
/// the kind bits that select its signed program's keys and matrices, its derived verdict
/// and the digest of its exact raw pair), the digest of its P io (the exact profile its
/// transcript absorbed, `fs::io_digest`) and the conjunction of its four deferred
/// accumulator decisions.
pub(crate) struct ArchiveIncoming<'a> {
    pub(crate) facts: &'a IncomingProofFacts,
    /// Original verifier input, before the total decoder selects its fallback.
    pub(crate) exact_pair_bytes: &'a crate::proof_bytes::SharedBytes,
    pub(crate) io_digest: crate::send_arithmetic::Source,
    pub(crate) corrections: crate::send_arithmetic::Source,
}

pub enum CompleteOperation {
    Send(crate::send::CompleteSend),
    Control(crate::control::CompleteControl),
    Receive(crate::receive::CompleteReceive),
}

impl OperationWitness<'_> {
    pub fn kind(&self) -> usize {
        match self {
            Self::Send(_) => SEND,
            Self::Control { .. } => CONTROL,
            Self::Receive(_) => RECEIVE,
            Self::ArchiveSent(_) => ARCHIVE_SENT,
        }
    }

    /// Λ_archive: a hard wallet predecessor and a total incoming receiver head.
    fn is_archive(&self) -> bool {
        matches!(self, Self::ArchiveSent(_))
    }
}

impl CompleteOperation {
    fn public_sources(
        &self,
    ) -> (
        [crate::send_arithmetic::Source; 3],
        [crate::send_arithmetic::Source; crate::bootstrap_context::FIELDS],
        [crate::send_arithmetic::Source; crate::bootstrap_context::LINEAGE_FIELDS],
    ) {
        use crate::send_arithmetic::Source;
        let statement = |s: &crate::statement::StatementCells| Source {
            array: s.local,
            cell: s.digest,
            instance: 0,
        };
        match self {
            Self::Send(op) => (
                [op.head(), statement(op.statement()), op.receipt().digest()],
                op.context(),
                op.lineage(),
            ),
            Self::Control(op) => (
                [op.head(), statement(op.statement()), op.receipt().digest()],
                op.context(),
                op.lineage(),
            ),
            Self::Receive(op) => (
                [op.head(), statement(op.statement()), op.receipt().digest()],
                op.context(),
                op.lineage(),
            ),
        }
    }
}

fn expose_operation(
    w: &mut Wiring<Fp>,
    family: usize,
    operation: &CompleteOperation,
    modes: usize,
) {
    if let CompleteOperation::Control(op) = operation {
        let mut binding = crate::certificate::Cells::new(family);
        binding.a.name = "Control relation mode joins";
        for (index, source) in op.mode().inputs().into_iter().enumerate() {
            binding.eq(source.linear(), link(modes, 0, vec![Some(index)], Fp::ONE));
        }
        w.push(binding.a);
    }
    let (head, context, lineage) = operation.public_sources();
    for (offset, sources) in [
        (HEAD_IO, head.as_slice()),
        (crate::bootstrap_context::CONTEXT_IO, context.as_slice()),
        (crate::bootstrap_context::LINEAGE_IO, lineage.as_slice()),
    ] {
        let n = sources.len().next_power_of_two();
        let mut values = vec![Fp::ZERO; n];
        for (i, source) in sources.iter().enumerate() {
            values[i] = source.value(w);
        }
        let io = w.push(Array {
            name: "complete monetary public outputs",
            family,
            rho: n.trailing_zeros() as usize,
            r_count: sources.len(),
            fixed: false,
            lookups: Vec::new(),
            widths: vec![255],
            rows: Vec::new(),
            values: vec![values],
        });
        w.io_arrays.push((io, offset));
        let mut host = crate::certificate::Cells::new(family);
        host.a.name = "complete monetary public output bindings";
        for (i, source) in sources.iter().enumerate() {
            host.eq(source.linear(), link(io, 0, vec![Some(i)], Fp::ONE));
        }
        w.push(host.a);
    }
}

/// Compose real monetary semantics with the hard recursive wallet predecessor.
/// The incoming Receive branch additionally requires the total proof owner.
#[cfg(test)]
pub fn p_operation(
    witness: OperationWitness<'_>,
    gens: &PairGens,
    pairs: &[TracedPair],
    generators: &GeneratorFolds,
) -> Result<(Wiring<Fp>, PRecvIdx), &'static str> {
    RecursiveInputs::new(gens, pairs).primary(witness, generators)
}

/// Λ_archive's primary circuit: the payer's own head, of whatever kind it is, as the
/// hard predecessor (`pairs[0]`) and the receiver's folded head from the Credited
/// evidence, a signed Receive or later Send, as the total incoming slot (`pairs[1]`),
/// with the same verifier owners, verdict bits, corrected matrix claim and generator
/// folds as Receive. The receiver slot's kind bits are its verified io values; they
/// select its program's keys and matrices on both curves. The relation's receiver
/// verdict and correction inputs are derived here, never supplied by the host.
#[cfg(test)]
pub(crate) fn p_archive_operation(
    relation: &dyn ArchiveRelation,
    gens: &PairGens,
    pairs: &[TracedPair],
    generators: &GeneratorFolds,
) -> Result<(Wiring<Fp>, PRecvIdx), &'static str> {
    p_operation(
        OperationWitness::ArchiveSent(relation),
        gens,
        pairs,
        generators,
    )
}

/// Λ_archive's secondary circuit: S-recv's total incoming construction over the
/// same two slots. A five-kind program pins the ArchiveSent selector. The
/// receiver slot's P proof key is selected by the same shared kind bits, and its S
/// io is held to the exact projection of that kind.
#[cfg(test)]
pub(crate) fn s_archive_operation(
    gens: &PairGens,
    pairs: &[TracedPair],
    generators: &GeneratorFolds,
) -> (Wiring<crate::verifier::Fq>, SRecvIdx) {
    RecursiveInputs::new(gens, pairs).secondary(None, None, generators)
}

/// The verifier-owned conjunction of the total slot's four deferred accumulator
/// decisions, in native `decide_accumulators` order: the P and S matrix accumulators
/// (corrected-claim iff bits) and the P and S inherited generator accumulators.
/// Each bit is a shared value bound by `bind_verdict` to its verifier cell in the
/// P (2, 5) or S (3, 7) circuit; the pair link makes both circuits read one vector.
fn correction_conjunction(
    w: &mut Wiring<Fp>,
    family: usize,
    shared: usize,
    verdict_at: usize,
) -> crate::send_arithmetic::Source {
    let mut c = crate::certificate::Cells::new(family);
    c.a.name = "total incoming deferred accumulator correction conjunction";
    let mut product = None;
    let mut v = Fp::ONE;
    for i in [2, 3, 5, 7] {
        let bit = c.cell(w.arrays[shared].values[0][verdict_at + i], 1);
        c.eq(
            own(bit, 1),
            link(shared, 0, vec![Some(verdict_at + i)], Fp::ONE),
        );
        c.a.rows.push([own(bit, 1), own(bit, 1), own(bit, 1)]);
        v *= c.a.values[bit][0];
        let next = c.cell(v, 1);
        c.a.rows.push([
            product
                .map(|k| own(k, 1))
                .unwrap_or_else(|| constant(vec![Fp::ONE])),
            own(bit, 1),
            own(next, 1),
        ]);
        product = Some(next);
    }
    let array = w.push(c.a);
    crate::send_arithmetic::Source {
        array,
        cell: product.unwrap(),
        instance: 0,
    }
}

/// The monetary backend's identity rule, for its total slot (Receive's
/// incoming pair) and its hard slots (every predecessor) alike: the native
/// rule, whatever the generator folding. Its hard slots then agree with
/// native verification on identity points too.
pub(crate) const OPERATION_IDENTITY: crate::points::IdentityPoints =
    crate::points::IdentityPoints::Native;

/// The benchmark relations' identity rule (`p_circuit`, `s_circuit`: hard
/// slots only, no generator fold and no verdict): hard-slot strictness, as
/// their incomplete ladders always had.
pub(crate) const BENCHMARK_IDENTITY: crate::points::IdentityPoints =
    crate::points::IdentityPoints::Refused;

/// P-recv in the uniform layout: the own relation; for each incoming pair the
/// P proof's scalar side (with its io digest) and the S proof's points side;
/// the binding chain over every shared value; the fold of the verified P
/// proofs' matrix claims. One permutation pool holds the statement sponge,
/// the insertions, both S transcripts and both io digests.
pub fn p_recv(gens: &PairGens, pairs: &[TracedPair], key: &WalletKey) -> (Wiring<Fp>, PRecvIdx) {
    p_circuit(&Op::RECEIVE, gens, pairs, key)
}

/// P-send in the uniform layout: Send's own relation and the wallet's
/// predecessor pair, otherwise as P-recv.
pub fn p_send(gens: &PairGens, pred: &TracedPair, key: &WalletKey) -> (Wiring<Fp>, PRecvIdx) {
    p_circuit(&Op::SEND, gens, std::slice::from_ref(pred), key)
}

/// Whether a verified proof's circuit has a wallet row.
fn has_wallet<C: iroha_pasta::PastaCurve>(tr: &crate::verifier::Trace<C>) -> bool {
    tr.circuit.as_ref().is_some_and(|c| c.wallet_rows > 0)
}

/// The verified P proofs' table commitments as shared values (four limbs
/// each, from their io), for the pairs whose P circuit has a wallet row:
/// appended to `values`; returns each pair's first index.
fn table_values(pairs: &[TracedPair], values: &mut Vec<u128>) -> Vec<Option<usize>> {
    pairs
        .iter()
        .map(|pr| {
            has_wallet(&pr.tr_p).then(|| {
                let at = values.len();
                for k in 0..4 {
                    let r = pr.inst_p.io[TABLE_IO + k].to_repr();
                    let r = r.as_ref();
                    assert!(r[16..].iter().all(|b| *b == 0), "a 128-bit limb");
                    values.push(u128::from_le_bytes(r[..16].try_into().unwrap()));
                }
                at
            })
        })
        .collect()
}

/// Ties each verified P proof's table-commitment limbs (its scalar side's io
/// fold leaves at `TABLE_IO`) to its shared values, which the S circuit pins
/// its wallet row's commitment to; with `own`, the predecessor's (pair 0)
/// also to this circuit's own table io: one wallet, one table.
fn table_ties(
    w: &mut Wiring<Fp>,
    host: usize,
    ios: &[usize],
    offs: &[Option<usize>],
    shared: usize,
    own: Option<usize>,
) {
    let one = Fp::ONE;
    for (i, (&io, off)) in ios.iter().zip(offs).enumerate() {
        let Some(off) = *off else { continue };
        let leaves = (1usize << w.arrays[io].rho) / 2;
        for k in 0..4 {
            let sh = link(shared, 0, vec![Some(off + k)], -one);
            let rows = [
                Some(plus(
                    &link(io, 0, vec![Some(leaves + TABLE_IO + k)], one),
                    &sh,
                )),
                own.filter(|_| i == 0)
                    .map(|own| plus(&link(own, 0, vec![Some(k)], one), &sh)),
            ];
            for row in rows.into_iter().flatten() {
                w.arrays[host]
                    .rows
                    .push([row, constant(vec![one]), Vec::new()]);
            }
        }
    }
}

/// An operation's P circuit: `op`'s own relation, signed with the wallet's
/// `key`, over the incoming `pairs` on `gens`' polynomials (Receive: the
/// predecessor and the payer's Send; Send: the predecessor). Its kind and
/// its table commitment (the wallet's, as the issuer certified it at
/// Bootstrap) are public io; the key's comb tables are its wallet row.
pub fn p_circuit(
    op: &Op,
    gens: &PairGens,
    pairs: &[TracedPair],
    key: &WalletKey,
) -> (Wiring<Fp>, PRecvIdx) {
    p_circuit_with_predecessor(op, gens, pairs, key, pairs[0].inst_p.io[HEAD_IO])
}

/// Builds all the own-statement hashes and signatures from the supplied
/// predecessor witness. Its equality to proof 0's head is a circuit
/// constraint, not a host-side assertion. Tests deliberately supply a
/// different, correctly signed predecessor to exercise that boundary.
fn p_circuit_with_predecessor(
    op: &Op,
    gens: &PairGens,
    pairs: &[TracedPair],
    key: &WalletKey,
    predecessor: Fp,
) -> (Wiring<Fp>, PRecvIdx) {
    p_circuit_impl(
        op,
        &RecursiveInputs::new(gens, pairs),
        Some(key),
        predecessor,
        None,
        None,
        BENCHMARK_IDENTITY,
    )
    .expect("benchmark relation")
}

fn p_circuit_impl(
    op: &Op,
    inputs: &RecursiveInputs<'_>,
    key: Option<&WalletKey>,
    predecessor: Fp,
    operation: Option<OperationWitness<'_>>,
    generators: Option<&GeneratorFolds>,
    identity: crate::points::IdentityPoints,
) -> Result<(Wiring<Fp>, PRecvIdx), &'static str> {
    use crate::points::{PointsBuilder, SharedMap};
    use iroha_pasta::Ep as Pallas;
    let (gens, pairs) = (inputs.gens, inputs.pairs);
    let archive = operation.as_ref().is_some_and(OperationWitness::is_archive);
    let total_incoming = archive || matches!(&operation, Some(OperationWitness::Receive(_)));
    let mode = match &operation {
        Some(OperationWitness::Control { witness, .. }) => Some(witness.mode),
        _ => None,
    };
    if total_incoming && pairs.len() != 2 {
        return Err("Receive needs predecessor and incoming Send");
    }
    let kinds = slot_kinds(gens, pairs, archive);
    let mut w = Wiring::<Fp>::sealed();
    let gfam = w.family(0, 1);
    let e_out = w.reserve();
    let e_v = w.reserve();
    let e_zero = constant_entries(&mut w, gfam, "zero word", &[vec![Fp::ZERO]]);
    let mut pool = Pool::new(Fp::from(NODE_DOMAIN));
    let installed = gens.defer_p.kinds.len();
    if !archive || installed == crate::deferral::MAX_KINDS {
        let own_kind = if archive { ARCHIVE_SENT } else { op.kind };
        kind_pin_in(&mut w, gfam, installed, own_kind);
    }
    let (own_idx, own_table) = if let Some(key) = key {
        let own = own_relation_with_head(
            &mut w,
            &mut pool,
            e_out,
            e_zero,
            gfam,
            op,
            key,
            None,
            Some(predecessor),
        );
        let (table, _) = table_io(&mut w, gfam, &wallet_table_commitment(&key.q, &gens.p));
        w.wallet = Some((own.comb + nonnative::A_WTABLE, TABLE_IO));
        (Some(own), Some(table))
    } else {
        (None, None)
    };
    // Shared values: per pair, the P proof's then the S proof's; then each
    // pair's two kind bits (here the P proof's io bits, in S the S proof's:
    // the binding makes them one); then the P proofs' table commitments.
    let (mut values, offsets) = binding_values(pairs);
    let kind_at = values.len();
    values.extend(kind_values(&kinds, gens.defer_p.kinds.len()));
    let mode_at = values.len();
    if let Some(mode) = mode {
        values.extend(mode.bits().map(u128::from));
    }
    let table_offs = table_values(pairs, &mut values);
    let generator_offsets = generators.map(|g| g.append_shared(&mut values));
    let incoming = total_incoming.then(|| inputs.incoming());
    let wire_at = values.len();
    if let Some(incoming) = incoming {
        values.extend(crate::proof_bytes::shared_words(&incoming.wire.bytes));
    }
    let verdict_at = values.len();
    if let Some(incoming) = incoming {
        values.extend(incoming.verdicts);
    }
    // The S proofs' points sides; a slot whose kind bits come from its io
    // pins the S proof's fixed rows to the admitted key those bits select.
    let mut pb = PointsBuilder::<Pallas>::new(&mut w, e_out, e_v, e_zero, identity);
    let mut proof_points = Vec::new();
    for (i, (pr, &(off_p, off_s, len_p))) in pairs.iter().zip(&offsets).enumerate() {
        let w = off_p + link_word_at(&pr.tr_p);
        let sm = SharedMap {
            base: off_s,
            other: Some([w, w + 1]),
            r: Some([off_p + len_p - 2, off_p + len_p - 1]),
        };
        let keys = slot_keys(
            gens.keys_s.as_ref(),
            kinds[i].1,
            kind_at + kind_stride(installed) * i,
        );
        if total_incoming && i == 1 {
            proof_points.push(pb.verify_keyed_total(
                &mut pool,
                &pr.shape_s,
                &gens.s,
                &pr.proof_s,
                &pr.claims_s,
                &pr.tr_s,
                sm,
                keys.as_ref(),
                None,
            ));
        } else {
            proof_points.push(pb.verify_keyed(
                &mut pool,
                &pr.shape_s,
                &gens.s,
                &pr.proof_s,
                &pr.claims_s,
                &pr.tr_s,
                sm,
                keys.as_ref(),
                None,
            ));
        }
    }
    let generator_equalities = generators.map(|g| {
        let token = pb.generator_fold(
            &mut pool,
            &gens.s,
            &g.s,
            &g.ts,
            generator_offsets.unwrap().1,
        );
        (0..2)
            .map(|slot| {
                pb.generator_source_equals_proof(
                    &token,
                    2 * slot,
                    &proof_points[slot % pairs.len()],
                )
            })
            .collect::<Vec<_>>()
    });
    // The binding chain: the shared values and mu in the first phase, the
    // chain in the link phase (rho and R are the link's io).
    let mu = generators.map_or_else(
        || binding_mu(&values),
        |g| BigUint::from_bytes_le(&g.mu.to_repr()),
    );
    let shared = p_binding(&mut w, gfam, &mu, &values);
    let modes = operation
        .as_ref()
        .map(|_| bind_mode_io(&mut w, gfam, mode.map(|m| (m, shared, mode_at))));
    let n_sh = 1usize << w.arrays[shared].rho;
    w.set_export(e_v, shared, vec![own(0, n_sh)]);
    // The P proofs' scalar sides and their io digests.
    let _table = endo_table(&mut w, gfam);
    let mut scalars = Vec::new();
    for (i, (pr, &(off_p, _, _))) in pairs.iter().zip(&offsets).enumerate() {
        let ch2: Vec<Fp> = pr
            .tr_p
            .circuit
            .as_ref()
            .map_or(vec![Fp::ZERO; 2], |c| c.phase2.clone());
        let kind = &gens.defer_p.kinds[kinds[i].0];
        let evals = |rx: &[Fp], ry: &[Fp]| (kind.eval)(&ch2, rx, ry);
        scalars.push(scalar_into::<iroha_pasta::Eq>(
            &mut w,
            gfam,
            shared,
            off_p,
            &pr.shape_p,
            &pr.inst_p,
            &pr.proof_p,
            &pr.claims_p,
            &pr.tr_p,
            &evals,
        ));
    }
    let items: Vec<IoDigest<Fp>> = pairs
        .iter()
        .zip(&offsets)
        .zip(&scalars)
        .flat_map(|((pr, &(off_p, _, _)), sc)| {
            let mut v = vec![IoDigest {
                io: &pr.inst_p.io,
                limb: io_limb(&pr.tr_p, off_p),
                fold: sc.io,
                slots: (0..pr.inst_p.io.len()).collect(),
            }];
            if pr
                .tr_p
                .circuit
                .as_ref()
                .is_some_and(|c| c.late_digest.is_some())
            {
                v.push(IoDigest {
                    io: &pr.proof_p.late,
                    limb: late_limb(&pr.tr_p, &pr.claims_p, off_p),
                    fold: sc.io,
                    slots: pr.tr_p.circuit.as_ref().unwrap().late_slots.clone(),
                });
            }
            v
        })
        .collect();
    for (pr, sc) in pairs.iter().zip(&scalars) {
        assert_io_bound(&pr.inst_p, &pr.tr_p, &items, sc.io, true);
    }
    let io_digest = io_digests(&mut w, &mut pool, gfam, e_out, e_zero, shared, &items);
    // Λ_archive's receiver slot: the digest cell of its P io, the exact profile its
    // transcript absorbed (the shared io-digest limbs it replays equal this cell).
    let incoming_io_digest = archive.then(|| {
        let at = items
            .iter()
            .position(|it| std::ptr::eq(it.io, pairs[1].inst_p.io.as_slice()))
            .expect("the receiver slot's io digest item");
        assert_eq!(
            w.arrays[io_digest].values[0][at],
            crate::fs::io_digest(&pairs[1].inst_p.io),
            "the receiver profile digest"
        );
        crate::send_arithmetic::Source {
            array: io_digest,
            cell: 0,
            instance: at,
        }
    });
    // The verified P proofs' matrix claims, deferred: folded into the
    // circuit's accumulator (no in-circuit matrix evaluation).
    let proofs: Vec<_> = pairs
        .iter()
        .zip(&scalars)
        .map(|(pr, sc)| (&pr.shape_p, &pr.inst_p, &pr.tr_p, sc, &pr.acc_p))
        .collect();
    let benchmark_mask: Vec<Fp>;
    let matrix_mask: &[Fp] = match generators {
        Some(g) => &g.matrix_mask_p[..],
        None => {
            benchmark_mask = benchmark_matrix_fold_mask(PRIMARY_MATRIX_MASK, gens.defer_p.n());
            &benchmark_mask
        }
    };
    let defer = defer_into_mode::<iroha_pasta::Eq>(
        &mut w,
        gfam,
        &gens.defer_p,
        &proofs,
        &kinds,
        (shared, kind_at),
        matrix_mask,
        incoming.map(|v| v.primary_matrix),
    );
    let linked: Vec<(bool, usize)> = pairs
        .iter()
        .zip(&scalars)
        .map(|(pr, sc)| (has_link_io(&pr.tr_p), sc.io))
        .collect();
    link_ties(&mut w, defer.fold.values, &linked, &offsets, shared, true);
    let ios: Vec<usize> = scalars.iter().map(|sc| sc.io).collect();
    table_ties(
        &mut w,
        defer.fold.values,
        &ios,
        &table_offs,
        shared,
        own_table,
    );
    if let Some(own_idx) = &own_idx {
        let context_values: [Fp; crate::bootstrap_context::FIELDS] = pairs[0].inst_p.io
            [crate::bootstrap_context::CONTEXT_IO
                ..crate::bootstrap_context::CONTEXT_IO + crate::bootstrap_context::FIELDS]
            .try_into()
            .expect("predecessor context");
        crate::bootstrap_context::inherit(&mut w, gfam, &context_values, scalars[0].io);
        predecessor_head_tie(
            &mut w,
            defer.fold.values,
            own_idx.head.as_ref().expect("a transition head").context,
            scalars[0].io,
        );
    }
    let mut rng = SpikeRng::new(b"p-recv pool");
    let pidx = pool.build(&mut w, e_out, &mut rng);
    let points = pb.build(&mut w, gfam, shared, false);
    if let Some(g) = generators {
        let starts = generator_offsets.unwrap();
        generator_integration::bind_relation(&mut w, gfam, shared, starts, &scalars[0]);
        let inherited = generator_integration::scalar_bind(
            &mut w,
            gfam,
            shared,
            starts.0,
            &g.p,
            &g.tp,
            &scalars,
            total_incoming,
        );
        for (slot, equality) in generator_equalities.as_ref().unwrap().iter().enumerate() {
            let port = equality.validity(&points);
            if total_incoming && slot == 1 {
                bind_verdict(
                    &mut w,
                    gfam,
                    VerifierCell {
                        array: port.0,
                        cell: port.1,
                        instance: port.2,
                    },
                    shared,
                    verdict_at + 6,
                );
            } else {
                generator_integration::require_true(&mut w, gfam, port);
            }
        }
        if let Some(bit) = inherited {
            bind_verdict(&mut w, gfam, bit, shared, verdict_at + 5);
        }
    }
    let incoming = if let Some(wire) = incoming.map(|v| &v.wire) {
        let token = &proof_points[1];
        let (array, cell, instance) = token.validity(&points);
        bind_verdict(
            &mut w,
            gfam,
            VerifierCell {
                array,
                cell,
                instance,
            },
            shared,
            verdict_at + 1,
        );
        bind_verdict(
            &mut w,
            gfam,
            defer.incoming_validity.expect("corrected P claim"),
            shared,
            verdict_at + 2,
        );
        let bytes = crate::proof_bytes::append_shared(&mut w, gfam, &wire.bytes, shared, wire_at);
        let selected = incoming_codec::select(
            &mut w, gfam, &bytes, wire, &pairs[1], shared, verdict_at, true,
        );
        bind_proof_points(
            &mut w,
            gfam,
            &selected,
            wire.secondary,
            &pairs[1].proof_s,
            token,
            &points,
        );
        bind_proof_scalars::<iroha_pasta::Eq>(
            &mut w,
            gfam,
            &selected,
            wire.primary,
            &pairs[1].proof_p,
            &pairs[1].tr_p,
            &scalars[1],
            shared,
            offsets[1].0,
        );
        let facts = incoming_facts(
            &mut w,
            gfam,
            scalars[1].io,
            &bytes,
            &selected,
            &wire.bytes,
            shared,
            verdict_at,
            offsets[1].0 + offsets[1].2 - 2,
        );
        Some((facts, bytes))
    } else {
        None
    };
    if let Some(operation) = operation {
        let predecessor = VerifiedPredecessor::from_verified_slot(&w, scalars[0].io);
        let complete =
            match operation {
                OperationWitness::Send(witness) => Some(CompleteOperation::Send(
                    crate::send::append(&mut w, gfam, witness, &predecessor)?,
                )),
                OperationWitness::Control { root, witness } => Some(CompleteOperation::Control(
                    crate::control::append(&mut w, gfam, root, witness, &predecessor)?,
                )),
                OperationWitness::Receive(witness) => {
                    Some(CompleteOperation::Receive(crate::receive::append(
                        &mut w,
                        gfam,
                        witness,
                        &predecessor,
                        &incoming.as_ref().expect("total incoming owner").0,
                    )?))
                }
                // The receiver verdict, kind, profile digest and corrections come only from
                // this circuit's total verifier; the relation exposes its own successor profile.
                OperationWitness::ArchiveSent(relation) => {
                    let (facts, exact_pair_bytes) =
                        incoming.as_ref().expect("total incoming owner");
                    let corrections = correction_conjunction(&mut w, gfam, shared, verdict_at);
                    relation.append(
                        &mut w,
                        gfam,
                        &predecessor,
                        &ArchiveIncoming {
                            facts,
                            exact_pair_bytes,
                            io_digest: incoming_io_digest.expect("receiver profile digest"),
                            corrections,
                        },
                    )?;
                    None
                }
            };
        if let Some(complete) = &complete {
            expose_operation(
                &mut w,
                gfam,
                complete,
                modes.expect("monetary mode profile"),
            );
        }
    }
    let mut seen = std::collections::HashSet::new();
    w.tables.retain(|(_, t)| seen.insert(*t));
    let mut own_idx = own_idx;
    if let Some(own) = &mut own_idx {
        own.pool = pidx;
    }
    Ok((
        w,
        PRecvIdx {
            own: own_idx,
            points,
            scalars,
            shared,
            values: values.len(),
            kind_at,
            tables: table_offs,
            defer,
        },
    ))
}

/// Whether a verified proof's circuit reads the link's io.
fn has_link_io<C: iroha_pasta::PastaCurve>(tr: &crate::verifier::Trace<C>) -> bool {
    tr.circuit.as_ref().is_some_and(|c| !c.link_io.is_empty())
}

/// Ties each verified circuit proof's link io (its io fold's leaves at the
/// link's slots) to the pair's shared values: rho's two limbs (the second
/// proof's first challenge, at `off_s`) and R's (the first proof's last two
/// shared values). Both transcripts' link words carry these limbs, so the
/// rho and R a verified proof's circuit read are the link's: its chain ends
/// at the R both proofs absorbed. `split`: the proofs read each limb as an
/// io value (P); else one value lo + 2^128 hi (S). `host`: a one-instance
/// array the rows join. `proofs`: (reads the link's io, io fold array).
fn link_ties<S: Scalar>(
    w: &mut Wiring<S>,
    host: usize,
    proofs: &[(bool, usize)],
    offsets: &[(usize, usize, usize)],
    shared: usize,
    split: bool,
) {
    let one = S::ONE;
    let two128 = S::from(2u64).pow_vartime([128u64]);
    let sh = |k: usize, c: S| link(shared, 0, vec![Some(k)], c);
    for (&(linked, io), &(off_p, off_s, len_p)) in proofs.iter().zip(offsets) {
        if !linked {
            continue;
        }
        let leaves = (1usize << w.arrays[io].rho) / 2;
        let leaf = |slot: usize| link(io, 0, vec![Some(leaves + slot)], one);
        let words = [
            (LINK_RHO_IO, [off_s, off_s + 1]),
            (LINK_R_IO, [off_p + len_p - 2, off_p + len_p - 1]),
        ];
        for (slot, [lo, hi]) in words {
            let rows: Vec<Lin<S>> = if split {
                vec![
                    plus(&leaf(slot), &sh(lo, -one)),
                    plus(&leaf(slot + 1), &sh(hi, -one)),
                ]
            } else {
                vec![plus(&leaf(slot), &plus(&sh(lo, -one), &sh(hi, -two128)))]
            };
            for r in rows {
                w.arrays[host]
                    .rows
                    .push([r, constant(vec![one]), Vec::new()]);
            }
        }
    }
}

/// The io slots `link_ties` binds in a linked proof's io fold: rho's and R's
/// limbs (`split`, P) or their values (S).
fn link_tie_slots(split: bool) -> Vec<usize> {
    if split {
        vec![LINK_RHO_IO, LINK_RHO_IO + 1, LINK_R_IO, LINK_R_IO + 1]
    } else {
        vec![LINK_RHO_IO, LINK_R_IO]
    }
}

/// Every io fold leaf of a verified proof that its scalar side leaves
/// unpinned (`scalar::bound_io_slots`) is bound by this circuit: by the
/// proof's io digests (`items` reading `fold`) or by its link ties. Any other
/// leaf the native verifier reads as zero, and so does the scalar side.
fn assert_io_bound<C: iroha_pasta::PastaCurve>(
    inst: &crate::r1cs::Instance<crate::ipa::F<C>>,
    tr: &crate::verifier::Trace<C>,
    items: &[IoDigest<crate::ipa::F<C>>],
    fold: usize,
    split: bool,
) {
    let mut covered: Vec<usize> = items
        .iter()
        .filter(|it| it.fold == fold)
        .flat_map(|it| it.slots.iter().copied())
        .collect();
    if has_link_io(tr) {
        covered.extend(link_tie_slots(split));
    }
    covered.sort_unstable();
    assert_eq!(
        covered,
        crate::scalar::bound_io_slots(inst, tr),
        "the io digests and link ties bind exactly the unpinned io fold leaves"
    );
}

/// The deferred matrix claims of the verified proofs whose scalar sides a
/// circuit holds (the pairs' P proofs in P-recv, their S proofs in S-recv),
/// folded into the circuit's accumulator.
pub struct DeferIdx<S> {
    pub fold: crate::deferral::FoldArrays,
    /// The four claims in curve order: proof 0's accumulator and fresh claim,
    /// proof 1's.
    pub claims: [crate::deferral::Claim<S>; 4],
    /// The fold's private mask (first phase), one element per coordinate.
    pub mask: Vec<S>,
    pub q: Vec<S>,
    /// Seconds to compute q natively (deg q + 1 evaluations of P).
    pub q_secs: f64,
    /// For total incoming verification, an iff comparison between the payer's
    /// original accumulator value and the corrected value folded below. The
    /// corrected value is authenticated by the resulting accumulator's native
    /// matrix check, not by the witness generator.
    pub incoming_validity: Option<VerifierCell>,
}

/// A verifier-owned scalar cell. Creation is restricted to verifier modules;
/// downstream monetary relations consume its location, never a host boolean.
#[derive(Clone, Copy, Debug)]
pub struct VerifierCell {
    pub array: usize,
    pub cell: usize,
    pub instance: usize,
}

impl VerifierCell {
    fn linear<S: Scalar>(self) -> Lin<S> {
        link(self.array, self.cell, vec![Some(self.instance)], S::ONE)
    }
}

/// Both halves of one wallet operation read the same traced proofs and
/// installed polynomials. The total incoming slot's native witnesses are
/// computed once from those borrowed inputs, including for a refused proof.
pub(crate) struct RecursiveInputs<'a> {
    gens: &'a PairGens,
    pairs: &'a [TracedPair],
    incoming: std::sync::OnceLock<IncomingEvidence>,
    incoming_generators: IncomingGeneratorDecisions,
}

/// A successful checked two-predecessor fold matched both original incoming claims
/// on both curves under this exact pair of generators and traced inputs.
enum IncomingGeneratorDecisions {
    Evaluate,
    VerifiedByFold,
}

impl<'a> RecursiveInputs<'a> {
    pub(crate) fn new(gens: &'a PairGens, pairs: &'a [TracedPair]) -> Self {
        Self {
            gens,
            pairs,
            incoming: std::sync::OnceLock::new(),
            incoming_generators: IncomingGeneratorDecisions::Evaluate,
        }
    }

    pub(crate) fn fold_verified_incoming(
        &mut self,
        sources: &crate::native::engine::VerifiedFoldSources<'_>,
        entropy: &crate::fs::ProofEntropy,
    ) -> Result<GeneratorFolds, &'static str> {
        let (gens, pairs) = sources.sources();
        if pairs.len() != 2 || !std::ptr::eq(self.gens, gens) || !std::ptr::eq(self.pairs, pairs) {
            return Err("verified incoming recursive inputs");
        }
        let folds = GeneratorFolds::prepare_verified(sources, entropy)?;
        self.incoming_generators = IncomingGeneratorDecisions::VerifiedByFold;
        Ok(folds)
    }

    fn incoming(&self) -> &IncomingEvidence {
        self.incoming.get_or_init(|| {
            IncomingEvidence::evaluate(self.gens, &self.pairs[1], &self.incoming_generators)
        })
    }

    #[cfg(test)]
    pub(crate) fn incoming_witness_values(&self) -> ([u128; incoming_codec::VERDICT_BITS], Fp, Fq) {
        let evidence = self.incoming();
        (
            evidence.verdicts,
            evidence.primary_matrix,
            evidence.secondary_matrix,
        )
    }

    pub(crate) fn primary(
        &self,
        witness: OperationWitness<'_>,
        folds: &GeneratorFolds,
    ) -> Result<(Wiring<Fp>, PRecvIdx), &'static str> {
        let op = if witness.is_archive() {
            Op::RECEIVE
        } else {
            Op {
                kind: witness.kind(),
                ..Op::SEND
            }
        };
        p_circuit_impl(
            &op,
            self,
            None,
            self.pairs[0].inst_p.io[HEAD_IO],
            Some(witness),
            Some(folds),
            OPERATION_IDENTITY,
        )
    }

    pub(crate) fn secondary(
        &self,
        own_kind: Option<usize>,
        mode: Option<crate::control::Mode>,
        folds: &GeneratorFolds,
    ) -> (Wiring<Fq>, SRecvIdx) {
        assert_eq!(
            own_kind == Some(CONTROL),
            mode.is_some(),
            "one mode for the Control program"
        );
        let archive = own_kind.is_none();
        if archive {
            assert_eq!(self.pairs.len(), 2, "payer predecessor and receiver head");
        }
        s_circuit_impl(
            own_kind,
            mode,
            self,
            archive || own_kind == Some(RECEIVE),
            Some(folds),
            OPERATION_IDENTITY,
        )
    }
}

struct IncomingEncoding {
    bytes: Vec<u8>,
    primary: usize,
    secondary: usize,
}

fn incoming_encoding(pair: &TracedPair) -> IncomingEncoding {
    use crate::bootstrap_context::{CONTEXT_IO, RELATION};
    let mut bytes = crate::carrier::PROJECTED_MAGIC.to_vec();
    bytes.extend_from_slice(&[1, 0]);
    for i in 0..2 {
        let value = pair.inst_p.io[CONTEXT_IO + RELATION + i].to_repr();
        assert!(
            value[16..].iter().all(|b| *b == 0),
            "relation identifier limb"
        );
        bytes.extend_from_slice(&value[..16]);
    }
    bytes.extend_from_slice(&pair.tr_p.link.expect("incoming linked P proof").3);
    let primary = bytes.len();
    bytes.extend_from_slice(&pair.proof_p.to_bytes());
    let secondary = bytes.len();
    bytes.extend_from_slice(&pair.proof_s.to_bytes());
    if let Some(original) = &pair.incoming_original {
        assert_eq!(
            original.len(),
            bytes.len(),
            "fixed profile candidate proof length"
        );
        bytes.clone_from(original);
    }
    IncomingEncoding {
        bytes,
        primary,
        secondary,
    }
}

struct IncomingEvidence {
    wire: IncomingEncoding,
    verdicts: [u128; incoming_codec::VERDICT_BITS],
    primary_matrix: Fp,
    secondary_matrix: Fq,
}

impl IncomingEvidence {
    fn evaluate(
        gens: &PairGens,
        pair: &TracedPair,
        generators: &IncomingGeneratorDecisions,
    ) -> Self {
        let wire = incoming_encoding(pair);
        let parse = incoming_codec::native_bits(pair, &wire);
        let primary_matrix = gens.defer_p.eval(&pair.acc_p.point);
        let secondary_matrix = gens.defer_s.eval(&pair.acc_s.point);
        let [own_p, inherited_p, own_s, inherited_s] = match generators {
            IncomingGeneratorDecisions::VerifiedByFold => [1; 4],
            IncomingGeneratorDecisions::Evaluate => [
                u128::from(crate::generator_claim::decide(
                    &gens.p,
                    &crate::ipa::Claim {
                        g: pair.proof_p.ipa.g_final,
                        us: pair.tr_p.us.clone(),
                    },
                )),
                u128::from(
                    inherited_generator_claim(&pair.tr_p, &gens.p)
                        .is_ok_and(|c| crate::generator_claim::decide(&gens.p, &c)),
                ),
                u128::from(crate::generator_claim::decide(
                    &gens.s,
                    &crate::ipa::Claim {
                        g: pair.proof_s.ipa.g_final,
                        us: pair.tr_s.us.clone(),
                    },
                )),
                u128::from(
                    inherited_generator_claim(&pair.tr_s, &gens.s)
                        .is_ok_and(|c| crate::generator_claim::decide(&gens.s, &c)),
                ),
            ],
        };
        let verdicts = [
            u128::from(pair.tr_p.accepts),
            u128::from(pair.tr_s.accepts),
            u128::from(primary_matrix == pair.acc_p.value),
            u128::from(secondary_matrix == pair.acc_s.value),
            own_p,
            inherited_p,
            own_s,
            inherited_s,
            parse[0],
            parse[1],
        ];
        Self {
            wire,
            verdicts,
            primary_matrix,
            secondary_matrix,
        }
    }
}

#[cfg(test)]
fn incoming_verdict_values(
    gens: &PairGens,
    pair: &TracedPair,
) -> [u128; incoming_codec::VERDICT_BITS] {
    IncomingEvidence::evaluate(gens, pair, &IncomingGeneratorDecisions::Evaluate).verdicts
}

fn bind_verdict<S: Scalar>(
    w: &mut Wiring<S>,
    family: usize,
    actual: VerifierCell,
    shared: usize,
    index: usize,
) {
    w.push(Array {
        name: "cross-pair total verifier verdict",
        family,
        rho: 0,
        r_count: 1,
        fixed: false,
        lookups: Vec::new(),
        widths: vec![1],
        values: vec![vec![S::ZERO]],
        rows: vec![[
            plus(
                &actual.linear(),
                &link(shared, 0, vec![Some(index)], -S::ONE),
            ),
            constant(vec![S::ONE]),
            Vec::new(),
        ]],
    });
}

fn word_offsets<C: iroha_pasta::PastaCurve>(
    proof: &crate::spartan::Proof<C>,
    start: usize,
) -> (Vec<usize>, Vec<usize>) {
    let mut at = start;
    let mut points = Vec::new();
    let mut scalars = Vec::new();
    for _ in &proof.rows {
        points.push(at);
        at += 32;
    }
    for _ in &proof.late {
        scalars.push(at);
        at += 32;
    }
    for _ in &proof.outer {
        points.push(at);
        at += 32;
    }
    for _ in &proof.v {
        scalars.push(at);
        at += 32;
    }
    for _ in &proof.inner {
        points.push(at);
        at += 32;
    }
    for _ in &proof.ipa.lr {
        points.extend([at, at + 32]);
        at += 64;
    }
    points.extend([at, at + 32]);
    at += 64;
    scalars.extend([at, at + 32]);
    (points, scalars)
}

fn bind_proof_scalars<C: iroha_pasta::PastaCurve>(
    w: &mut Wiring<crate::ipa::F<C>>,
    family: usize,
    bytes: &crate::proof_bytes::SharedBytes,
    start: usize,
    proof: &crate::spartan::Proof<C>,
    tr: &crate::verifier::Trace<C>,
    sc: &ScalarIdx<crate::ipa::F<C>>,
    shared: usize,
    base: usize,
) where
    crate::ipa::F<C>: Scalar,
{
    use crate::scalar;
    type S<C> = crate::ipa::F<C>;
    let (_, offsets) = word_offsets(proof, start);
    let leaves = (1usize << w.arrays[sc.io].rho) / 2;
    let slots = &tr
        .circuit
        .as_ref()
        .expect("projected circuit proof")
        .late_slots;
    assert_eq!(slots.len(), proof.late.len(), "exact late IO projection");
    let mut sources: Vec<_> = slots
        .iter()
        .map(|slot| VerifierCell {
            array: sc.io,
            cell: 0,
            instance: leaves + slot,
        })
        .collect();
    sources.extend((0..3).map(|i| VerifierCell {
        array: sc.side + scalar::S_GLUE,
        cell: scalar::V0 + i,
        instance: 0,
    }));
    sources.push(VerifierCell {
        array: sc.side + scalar::S_GLUE,
        cell: scalar::Z1,
        instance: 0,
    });
    let full_at = base
        + tr.challenges
            .iter()
            .map(|(_, k, _)| {
                if *k == crate::verifier::Kind::Full {
                    2
                } else {
                    1
                }
            })
            .sum::<usize>();
    let z2 = w.push(Array {
        name: "final Schnorr z2 exact scalar",
        family,
        rho: 0,
        r_count: 1,
        fixed: false,
        lookups: Vec::new(),
        widths: vec![255],
        rows: vec![[
            plus(
                &own(0, 1),
                &plus(
                    &link(shared, 0, vec![Some(full_at + 16)], -S::<C>::ONE),
                    &link(
                        shared,
                        0,
                        vec![Some(full_at + 17)],
                        -S::<C>::from(2).pow_vartime([128]),
                    ),
                ),
            ),
            constant(vec![S::<C>::ONE]),
            Vec::new(),
        ]],
        values: vec![vec![proof.ipa.z2]],
    });
    sources.push(VerifierCell {
        array: z2,
        cell: 0,
        instance: 0,
    });
    assert_eq!(offsets.len(), sources.len());
    for (offset, source) in offsets.into_iter().zip(sources) {
        crate::proof_bytes::bind_scalar(w, family, bytes, offset, source);
    }
}

fn bind_proof_points<S: Scalar, C: iroha_pasta::PastaCurve>(
    w: &mut Wiring<S>,
    family: usize,
    bytes: &crate::proof_bytes::SharedBytes,
    start: usize,
    proof: &crate::spartan::Proof<C>,
    points: &crate::points::TotalPoints,
    built: &crate::points::PointsIdx,
) {
    let (offsets, _) = word_offsets(proof, start);
    let sources = points.wire_points(built);
    assert_eq!(sources.len(), offsets.len(), "exact proof point stream");
    for (offset, xy) in offsets.into_iter().zip(sources) {
        crate::proof_bytes::bind_point(
            w,
            family,
            bytes,
            offset,
            xy.map(|(array, cell, instance)| VerifierCell {
                array,
                cell,
                instance,
            }),
        );
    }
}

fn incoming_facts(
    w: &mut Wiring<Fp>,
    family: usize,
    io: usize,
    bytes: &crate::proof_bytes::SharedBytes,
    selected: &crate::proof_bytes::SharedBytes,
    raw: &[u8],
    shared: usize,
    verdict_at: usize,
    r_at: usize,
) -> IncomingProofFacts {
    use crate::{
        bootstrap_context::{CONTEXT_IO, RELATION},
        certificate::Cells,
    };
    crate::operation_auth::ensure_range(w, family);
    let leaves = (1usize << w.arrays[io].rho) / 2;
    let mut c = Cells::new(family);
    c.a.name = "exact incoming pair header and derived verifier conjunction";
    for (i, b) in crate::carrier::PROJECTED_MAGIC
        .iter()
        .chain(&[1, 0])
        .enumerate()
    {
        c.eq(bytes.byte(i).linear(), constant(vec![Fp::from(*b as u64)]));
    }
    for i in 0..2 {
        c.eq(
            bytes.packed(10 + 16 * i, 16),
            link(
                io,
                0,
                vec![Some(leaves + CONTEXT_IO + RELATION + i)],
                Fp::ONE,
            ),
        );
        c.eq(
            selected.packed(42 + 16 * i, 16),
            link(shared, 0, vec![Some(r_at + i)], Fp::ONE),
        );
    }
    let mut product = None;
    let mut v = Fp::ONE;
    for i in 0..incoming_codec::VERDICT_BITS {
        let bit = c.cell(w.arrays[shared].values[0][verdict_at + i], 1);
        c.eq(
            own(bit, 1),
            link(shared, 0, vec![Some(verdict_at + i)], Fp::ONE),
        );
        c.a.rows.push([own(bit, 1), own(bit, 1), own(bit, 1)]);
        v *= c.a.values[bit][0];
        let next = c.cell(v, 1);
        c.a.rows.push([
            product
                .map(|k| own(k, 1))
                .unwrap_or_else(|| constant(vec![Fp::ONE])),
            own(bit, 1),
            own(next, 1),
        ]);
        product = Some(next);
    }
    let array = w.push(c.a);
    let proof_digest = crate::proof_bytes::append_digest(w, family, bytes, raw);
    IncomingProofFacts {
        io,
        leaves,
        validity: crate::send_arithmetic::Source {
            array,
            cell: product.unwrap(),
            instance: 0,
        },
        proof_digest,
    }
}

/// Per verified proof (proof `i` of kind `kinds[i]`): the incoming
/// accumulator, read from the last `n + 1` leaves of its scalar side's io
/// fold, and the fresh claim: kind, `r` (glue R1), `r_x` and `r_y` (the slot
/// data's challenge digits) and `r A + r^2 B + r^3 C` (glue M1 + M2 + M3, the
/// value its check uses). Links carry all of them: the scalar sides share the
/// global family.
///
/// The fold takes four claims, two slots of two. Receive verifies two proofs,
/// one per slot. Send and Load verify one, whose two claims fill both slots: a
/// repeated true claim folds into a true claim, and a false one still makes
/// the folded claim false except when the fold challenge hits a root of the
/// nonzero error polynomial `q - P(gamma)`: probability at most
/// `deg q` times the maximum atom of the full-width second-phase challenge
/// `ch[1]` (2/q on P or 1/p on S in the idealized model). The repetition is sound;
/// it only spends the second slot's fold work.
///
/// Kinds: four, at selector corners Receive (0, 0), Send (1, 0), Bootstrap
/// (0, 1) and Control (1, 1). A five-kind generation adds ArchiveSent at
/// (0, 0, 1). A fixed slot uses the circuit's constant kind coordinates.
/// A variable slot takes each coordinate from the verified proof's io and
/// binds it to the same coordinate on the other curve. Reserved corners
/// are excluded. A receiver slot restricts all coordinates above c0 to zero.
/// A fixed slot's bits equal its constant coordinates.
///
/// No flag replaces an incoming accumulator: a chain starts at a Bootstrap
/// proof, whose accumulator is the empty claim (`p_boot`, `s_boot`). That
/// claim sits at corner (1, 1), Control's corner, but its `r` coordinate is zero,
/// so every term `r A + r^2 B + r^3 C` vanishes and it holds with value zero on
/// any combined polynomial. Every other kind folds its predecessor's
/// accumulator as it is.
#[allow(clippy::type_complexity)]
#[cfg(test)]
pub fn defer_into<C: iroha_pasta::PastaCurve>(
    w: &mut Wiring<crate::ipa::F<C>>,
    gfam: usize,
    poly: &crate::deferral::MatPoly<crate::ipa::F<C>>,
    proofs: &[(
        &crate::r1cs::Shape,
        &crate::r1cs::Instance<crate::ipa::F<C>>,
        &crate::verifier::Trace<C>,
        &ScalarIdx<crate::ipa::F<C>>,
        &crate::deferral::Claim<crate::ipa::F<C>>,
    )],
    kinds: &[SlotKind],
    kind_shared: (usize, usize),
    mask: &[crate::ipa::F<C>],
) -> DeferIdx<crate::ipa::F<C>>
where
    crate::ipa::F<C>: Scalar,
{
    defer_into_mode(w, gfam, poly, proofs, kinds, kind_shared, mask, None)
}

/// Fold the predecessor and, for a total incoming slot, replace its inherited
/// value with the evaluation at the original point from the shared evidence.
/// Equality of the original and corrected values determines the matrix verdict.
///
/// Soundness uses the same committed-curve argument as every deferred claim:
/// a dishonest corrected value makes the final accumulator false except with
/// the folding error probability. The caller must verify both final native
/// accumulators and join both sides' verdicts into the Receive verdict.
#[allow(clippy::type_complexity, clippy::too_many_arguments)]
fn defer_into_mode<C: iroha_pasta::PastaCurve>(
    w: &mut Wiring<crate::ipa::F<C>>,
    gfam: usize,
    poly: &crate::deferral::MatPoly<crate::ipa::F<C>>,
    proofs: &[(
        &crate::r1cs::Shape,
        &crate::r1cs::Instance<crate::ipa::F<C>>,
        &crate::verifier::Trace<C>,
        &ScalarIdx<crate::ipa::F<C>>,
        &crate::deferral::Claim<crate::ipa::F<C>>,
    )],
    kinds: &[SlotKind],
    kind_shared: (usize, usize),
    mask: &[crate::ipa::F<C>],
    corrected_incoming: Option<crate::ipa::F<C>>,
) -> DeferIdx<crate::ipa::F<C>>
where
    crate::ipa::F<C>: Scalar,
{
    use crate::deferral::{self, C_P, Claim, V_V};
    use crate::scalar;
    type S<C> = crate::ipa::F<C>;
    if corrected_incoming.is_some() {
        assert_eq!(proofs.len(), 2, "wallet predecessor and incoming Send");
    }
    assert!(
        crate::fs::lean_schedule(),
        "the claim P(r, r_x, r_y) needs r_A, r_B, r_C = r, r^2, r^3"
    );
    assert!(
        (1..=2).contains(&proofs.len()) && kinds.len() == proofs.len(),
        "one or two verified proofs, each with its kind"
    );
    assert!(
        kinds.iter().all(|k| k.0 < poly.kinds.len()),
        "kinds of the polynomial"
    );
    // Slot s holds proof s % proofs.len(): the predecessor is proof 0.
    let slot_proof = |s: usize| s % proofs.len();
    let one = S::<C>::ONE;
    let n = poly.n();
    let installed = poly.kinds.len();
    let stride = kind_stride(installed);
    let mut claims: Vec<Claim<S<C>>> = Vec::new();
    for s in 0..2 {
        let i = slot_proof(s);
        let kind = kinds[i].0;
        let (shape, inst, tr, sc, acc) = proofs[i];
        let io = tr.circuit.as_ref().map_or(&inst.io[..], |c| &c.io_full[..]);
        // A circuit proof's accumulator is its late io (at LATE_IO, before
        // the link's io); a toy proof's, its io's tail.
        let base = tr.circuit.as_ref().map_or(io.len() - n - 1, |_| LATE_IO);
        let tail = &io[base..base + n + 1];
        assert!(
            tail[..n] == acc.point[..] && tail[n] == acc.value,
            "proof {i}'s io ends with its accumulator"
        );
        let r = tr.rabc[0];
        let ch2 = tr.circuit.as_ref().map_or(&[][..], |c| &c.phase2[..]);
        let (rx, ry): (Vec<S<C>>, Vec<S<C>>) = (tr.rx.concat(), tr.ry.concat());
        assert_eq!(
            shape.sx, poly.kinds[kind].sx,
            "the kind is the verified proof's circuit"
        );
        let point = poly.fresh_point(kind, r, ch2, &rx, &ry);
        // These are the scalar verifier's weighted matrix evaluations at this
        // transcript point. The fold links its fresh value to these same cells.
        let glue = &w.arrays[sc.side + scalar::S_GLUE];
        let value = glue.values[scalar::M1..scalar::M1 + 3]
            .iter()
            .map(|cell| cell[0])
            .sum();
        let mut inherited = acc.clone();
        if i == 1
            && let Some(corrected) = corrected_incoming
        {
            inherited.value = corrected;
        }
        claims.push(inherited);
        claims.push(Claim { point, value });
    }
    let claims: [Claim<S<C>>; 4] = claims.try_into().map_err(|_| ()).unwrap();
    let q_clock = std::time::Instant::now();
    assert_eq!(
        mask.len(),
        n,
        "one fold mask element per accumulator coordinate"
    );
    // The one-proof layout repeats the predecessor's two points in slots 2
    // and 3, but its fold curve adds `Z4(t) mask` in every coordinate and so
    // leaves the line through those points: every fold takes the general
    // restriction on its masked curve.
    let mut q = deferral::restrict(poly, &claims, mask);
    let q_secs = q_clock.elapsed().as_secs_f64();
    // A claim false on this polynomial (an accumulator from a hop whose
    // polynomial differs, before the chain restarts from a Bootstrap at the
    // fixed point): q bent through it, as a prover would have to; the folded
    // claim is then false.
    let l = deferral::lagrange4::<S<C>>();
    for (t, cl) in claims.iter().enumerate() {
        let off = cl.value - deferral::horner(&q, S::<C>::from(t as u64));
        if !bool::from(off.is_zero()) {
            // The fresh value must agree with the independent restriction at
            // its interpolation node. Only an inherited claim can need bending.
            assert!(
                t % 2 == 0,
                "fresh claim of proof {} holds",
                slot_proof(t / 2)
            );
            eprintln!(
                "deferral: claim {t} is false on this circuit's polynomial (warm-up chain); q bent through it"
            );
            for (e, c) in l[t].iter().enumerate() {
                q[e] += off * c;
            }
        }
    }
    let fold = deferral::fold_arrays(w, gfam, &claims, mask, &q);
    let nc = 1usize << w.arrays[fold.coords].rho;
    let on: Vec<S<C>> = (0..nc)
        .map(|j| if j < n { one } else { S::<C>::ZERO })
        .collect();
    let mut vrows: Vec<[Lin<S<C>>; 3]> = Vec::new();
    let mut incoming_validity = None;
    for s in 0..2 {
        let i = slot_proof(s);
        let (kind, set) = kinds[i];
        let from_io = set.from_io();
        let (shape, inst, tr, sc, _) = proofs[i];
        // The accumulator: io leaves (a circuit proof's late io).
        let n_io = 1usize << w.arrays[sc.io].rho;
        let base = tr
            .circuit
            .as_ref()
            .map_or(inst.io.len() - n - 1, |_| LATE_IO);
        let leaves = n_io / 2;
        let io_map: Vec<Option<usize>> = (0..nc)
            .map(|j| (j < n).then(|| leaves + base + j))
            .collect();
        // The proof's kind bits (once per proof): its io values at KIND_IO
        // and KIND_IO + 1 for a slot of any kind (each held boolean, not both
        // one), else the slot's constants; the pair's shared kind bits equal
        // them.
        let bit_io = |b: usize| {
            let at = if b == 2 { KIND_C2_IO } else { KIND_IO + b };
            link(sc.io, 0, vec![Some(leaves + at)], one)
        };
        if s == i {
            let corner = deferral::kind_corner(installed, kind).expect("an installed kind");
            for (b, kb) in corner[..stride].iter().copied().enumerate() {
                let shared_bit = link(
                    kind_shared.0,
                    0,
                    vec![Some(kind_shared.1 + stride * i + b)],
                    one,
                );
                let bit = if from_io {
                    bit_io(b)
                } else {
                    constant(vec![S::<C>::from(kb)])
                };
                vrows.push([
                    plus(&shared_bit, &scaled(&bit, -one)),
                    constant(vec![one]),
                    Vec::new(),
                ]);
                if from_io {
                    vrows.push([
                        bit_io(b),
                        plus(&constant(vec![one]), &scaled(&bit_io(b), -one)),
                        Vec::new(),
                    ]);
                }
            }
            if from_io {
                // Only installed corners: fewer than four kinds forbid
                // (1, 1), the empty claim's corner; five forbid the reserved
                // corners c0 c2 and c1 c2.
                let words: Vec<_> = (0..stride).map(bit_io).collect();
                set.append_domain_rows(&mut vrows, installed, &words);
            }
        }
        // The incoming accumulator, as the verified proof's late io says:
        // every slot folds it (a chain's first accumulator is a Bootstrap
        // proof's empty claim).
        let acc_row = plus(&own(C_P[2 * s], nc), &link(sc.io, 0, io_map, -one));
        let val_row = plus(
            &own(V_V[2 * s], 1),
            &link(sc.io, 0, vec![Some(leaves + base + n)], -one),
        );
        w.arrays[fold.coords]
            .rows
            .push([acc_row, constant(vec![one; nc]), Vec::new()]);
        if corrected_incoming.is_some() && i == 1 {
            incoming_validity = Some(corrected_claim_validity(
                w,
                gfam,
                VerifierCell {
                    array: fold.values,
                    cell: V_V[2 * s],
                    instance: 0,
                },
                VerifierCell {
                    array: sc.io,
                    cell: 0,
                    instance: leaves + base + n,
                },
            ));
        } else {
            vrows.push([val_row, constant(vec![one]), Vec::new()]);
        }
        // The fresh claim: constants (kind, padding), r, and the challenge
        // digits r_x, r_y.
        let (slot_a, glue) = (sc.side + scalar::S_SLOT, sc.side + scalar::S_GLUE);
        let slots = crate::spartan::slots(shape);
        let x_of = |s: usize| sc.slot_instances - slots.len() + s;
        let mut digit_maps: Vec<Vec<Option<usize>>> = vec![vec![None; nc]; shape.k];
        let mut place = |outer: bool, g: usize, j: usize| {
            let (s, sl) = slots
                .iter()
                .enumerate()
                .find(|(_, sl)| sl.outer == outer && sl.first <= g && g < sl.first + sl.k)
                .expect("a slot per variable");
            digit_maps[shape.k - sl.k + (g - sl.first)][j] = Some(x_of(s));
        };
        for g in 0..shape.sx {
            place(true, g, 4 + g);
        }
        for g in 0..shape.sz() {
            place(false, g, 4 + poly.x + g);
        }
        let mut fixed = poly.fixed_coords(kind);
        let (c1, c2) = (poly.c1_at(), poly.c2_at());
        let selector = |j: usize| j == 0 || Some(j) == c1 || Some(j) == c2;
        if from_io {
            // c0 and c1 are the proof's kind bits, not constants: the kinds
            // share a layout, so every other fixed coordinate is the same for
            // all of them.
            for other in 0..poly.kinds.len() {
                let f = poly.fixed_coords(other);
                assert!(
                    (0..n).filter(|&j| !selector(j)).all(|j| f[j] == fixed[j]),
                    "a slot of any kind: the kinds' padding agrees"
                );
            }
            for (j, f) in fixed.iter_mut().enumerate() {
                if selector(j) {
                    *f = None;
                }
            }
        }
        let consts: Vec<S<C>> = (0..nc)
            .map(|j| -fixed.get(j).copied().flatten().unwrap_or(S::<C>::ZERO))
            .collect();
        let mut row = plus(
            &vec![crate::uniform::Term {
                src: crate::uniform::Src::Own(C_P[2 * s + 1]),
                coef: on.clone().into(),
            }],
            &constant(consts),
        );
        if from_io {
            // c0 from io KIND_IO, c1 from KIND_IO + 1, c2 (five kinds, the
            // last coordinate) from KIND_C2_IO.
            row = plus(
                &row,
                &link(
                    sc.io,
                    0,
                    (0..nc)
                        .map(|j| {
                            if j == 0 {
                                Some(leaves + KIND_IO)
                            } else if Some(j) == c1 {
                                Some(leaves + KIND_IO + 1)
                            } else if Some(j) == c2 {
                                Some(leaves + KIND_C2_IO)
                            } else {
                                None
                            }
                        })
                        .collect(),
                    -one,
                ),
            );
        }
        for (d, map) in digit_maps.into_iter().enumerate() {
            row = plus(&row, &link(slot_a, scalar::T[d], map, -one));
        }
        row = plus(
            &row,
            &link(
                glue,
                scalar::R1,
                (0..nc).map(|j| (j == 1).then_some(0)).collect(),
                -one,
            ),
        );
        // alpha, beta: the verified circuit's second-phase challenges (a toy
        // kind fixes them to zero above).
        if poly.kinds[kind].deg != (0, 0) {
            for k in 0..2 {
                row = plus(
                    &row,
                    &link(
                        glue,
                        scalar::PH0 + k,
                        (0..nc).map(|j| (j == 2 + k).then_some(0)).collect(),
                        -one,
                    ),
                );
            }
        }
        w.arrays[fold.coords]
            .rows
            .push([row, constant(vec![one; nc]), Vec::new()]);
        let m_sum = (0..3).fold(own(V_V[2 * s + 1], 1), |acc, k| {
            plus(&acc, &link(glue, scalar::M1 + k, vec![Some(0)], -one))
        });
        vrows.push([m_sum, constant(vec![one]), Vec::new()]);
    }
    w.arrays[fold.values].rows.extend(vrows);
    // The folded claim is the proof's late io, after the early io (64 values
    // at most).
    deferral::expose(w, gfam, &fold, LATE_IO);
    DeferIdx {
        fold,
        claims,
        mask: mask.to_vec(),
        q,
        q_secs,
        incoming_validity,
    }
}

/// Biconditional equality, with a uniquely selected zero inverse. All
/// arithmetic remains hard even when the incoming accumulator is false.
fn corrected_claim_validity<S: Scalar>(
    w: &mut Wiring<S>,
    family: usize,
    corrected: VerifierCell,
    original: VerifierCell,
) -> VerifierCell {
    let delta = w.arrays[corrected.array].values[corrected.cell][corrected.instance]
        - w.arrays[original.array].values[original.cell][original.instance];
    let valid = if delta == S::ZERO { S::ONE } else { S::ZERO };
    let inverse = Option::<S>::from(delta.invert()).unwrap_or(S::ZERO);
    let difference = plus(&corrected.linear(), &scaled(&original.linear(), -S::ONE));
    let array = w.push(Array {
        name: "incoming corrected accumulator iff validity",
        family,
        rho: 0,
        r_count: 1,
        fixed: false,
        lookups: Vec::new(),
        widths: vec![1, 255],
        rows: vec![
            [
                own(0, 1),
                plus(&constant(vec![S::ONE]), &scaled(&own(0, 1), -S::ONE)),
                Vec::new(),
            ],
            [difference.clone(), own(0, 1), Vec::new()],
            [
                difference,
                own(1, 1),
                plus(&constant(vec![S::ONE]), &scaled(&own(0, 1), -S::ONE)),
            ],
            [own(0, 1), own(1, 1), Vec::new()],
        ],
        values: vec![vec![valid], vec![inverse]],
    });
    VerifierCell {
        array,
        cell: 0,
        instance: 0,
    }
}

/// One proof whose io digest the circuit computes: its io values, the
/// binding index of its io digest's low limb, its scalar side's io fold.
pub struct IoDigest<'a, S> {
    pub io: &'a [S],
    pub limb: usize,
    pub fold: usize,
    /// The authenticated circuit's IO slot of each digest word. Late claims
    /// need not occupy consecutive slots (the pairing link reserves its own).
    pub slots: Vec<usize>,
}

/// The io digests (rate-2 sponge from (0, 0, len) over the io values, as
/// `fs::io_digest`): permutations in the pool reading the io values from each
/// scalar side's io fold leaves; each digest (lane 0) equals lo + 2^128 hi of
/// its shared limbs.
pub fn io_digests<S: Scalar + PoseidonField>(
    w: &mut Wiring<S>,
    pool: &mut Pool<S>,
    gfam: usize,
    e_out: usize,
    e_zero: usize,
    shared: usize,
    items: &[IoDigest<S>],
) -> usize {
    let mut digests = Vec::new();
    let starts: Vec<Vec<S>> = items
        .iter()
        .map(|it| vec![S::ZERO, S::ZERO, S::from(it.io.len() as u64)])
        .collect();
    let e_start = constant_entries(w, gfam, "io digest starts", &starts);
    for (k, it) in items.iter().enumerate() {
        assert_eq!(it.io.len(), it.slots.len(), "digest projection length");
        let n_io = 1usize << w.arrays[it.fold].rho;
        let leaves = n_io / 2;
        let e_io = w.export(it.fold, vec![own(0, n_io)]);
        let (mut src, mut val) = (
            Src3::Entry(e_start, k),
            [starts[k][0], starts[k][1], starts[k][2]],
        );
        let mut last = 0;
        for (j, pair) in it.io.chunks(2).enumerate() {
            let i0 = leaves + it.slots[2 * j];
            let b = pair.get(1).copied().unwrap_or(S::ZERO);
            let lanes = [
                Some((e_io, i0)),
                if pair.len() > 1 {
                    Some((e_io, leaves + it.slots[2 * j + 1]))
                } else {
                    Some((e_zero, 0))
                },
            ];
            last = pool.chain(src, val, [pair[0], b], lanes);
            src = Src3::Out(last);
            val = pool.out(last);
        }
        assert!(
            val[0] == crate::fs::io_digest(it.io),
            "io digest in the pool"
        );
        digests.push((last, val, it.limb));
    }
    // The digests: (d, j1, j2) read from the pool, d = lo + 2^128 hi.
    let n = digests.len();
    let rho = n.next_power_of_two().trailing_zeros() as usize;
    let nn = 1usize << rho;
    let mut v = vec![vec![S::ZERO; nn]; 3];
    let (mut lo, mut hi) = (vec![None; nn], vec![None; nn]);
    let mut from = vec![None; nn];
    for (k, (perm, out, limb)) in digests.iter().enumerate() {
        for c in 0..3 {
            v[c][k] = out[c];
        }
        lo[k] = Some(*limb);
        hi[k] = Some(limb + 1);
        from[k] = Some((e_out, *perm));
    }
    let row = plus(
        &plus(&own(0, nn), &link(shared, 0, lo, -S::ONE)),
        &link(shared, 0, hi, -pw::<S>(128)),
    );
    let a = w.push(Array {
        name: "io digest",
        family: gfam,
        rho,
        r_count: n,
        fixed: false,
        lookups: Vec::new(),
        widths: vec![255; 3],
        rows: vec![[row, constant(vec![S::ONE; nn]), Vec::new()]],
        values: v,
    });
    w.import(a, vec![own(0, nn), own(1, nn), own(2, nn)], from);
    a
}

/// The binding index of a proof's io digest low limb (the first full scalar
/// after its challenges).
/// The binding index of a circuit proof's late io digest's low limb (last in
/// its shared values).
pub fn late_limb<C: iroha_pasta::PastaCurve>(
    tr: &crate::verifier::Trace<C>,
    claims: &[crate::ipa::Claim<C>],
    base: usize,
) -> usize {
    io_limb(tr, base) + 18 + 4 * claims.len()
}

/// Shared slots before a proof's pair-link challenge: none, since the link's
/// word follows the first phase's rows (all of a toy proof's), before any
/// other challenge.
pub fn link_word_at<C: iroha_pasta::PastaCurve>(_tr: &crate::verifier::Trace<C>) -> usize {
    0
}

pub fn io_limb<C: iroha_pasta::PastaCurve>(tr: &crate::verifier::Trace<C>, base: usize) -> usize {
    base + tr
        .challenges
        .iter()
        .map(|c| {
            if c.1 == crate::verifier::Kind::Full {
                2
            } else {
                1
            }
        })
        .sum::<usize>()
}

/// Shared values of the pairs in binding order (per pair the P proof's, then
/// the S proof's) and each pair's (P offset, S offset, P count).
fn binding_values(pairs: &[TracedPair]) -> (Vec<u128>, Vec<(usize, usize, usize)>) {
    let mut values: Vec<u128> = Vec::new();
    let mut offsets = Vec::new();
    for pr in pairs {
        let vp = crate::verifier::shared_values(&pr.tr_p, &pr.proof_p, &pr.claims_p);
        let vs = crate::verifier::shared_values(&pr.tr_s, &pr.proof_s, &pr.claims_s);
        offsets.push((values.len(), values.len() + vp.len(), vp.len()));
        values.extend(vp);
        values.extend(vs);
    }
    (values, offsets)
}

/// The link's io slots, past the header's io (0..64) and the folded claim's
/// late io (64..64 + n + 1, below 124): rho at 124 (P reads its two 128-bit
/// limbs, at 124 and 125), R at 126 (P: 126 and 127).
pub const LINK_RHO_IO: usize = 124;
pub const LINK_R_IO: usize = 126;
/// The folded claim's late io (after the early io).
pub const LATE_IO: usize = 64;

/// A 32-byte word (a sponge word or R) as two 128-bit limbs, low first.
pub fn word_limbs(word: &[u8; 32]) -> [u128; 2] {
    [
        u128::from_le_bytes(word[..16].try_into().unwrap()),
        u128::from_le_bytes(word[16..].try_into().unwrap()),
    ]
}

/// A 32-byte word as a field element: lo + 2^128 hi (reduced, as a circuit
/// recomposes it from the two limbs).
pub fn word_scalar<S: Scalar>(word: &[u8; 32]) -> S {
    let [lo, hi] = word_limbs(word);
    S::from_u128(lo) + S::from(2u64).pow_vartime([128u64]) * S::from_u128(hi)
}

/// The binding chain's mask mu, one value for both circuits of a pair,
/// derived from the pair's shared values so the two circuits agree without a
/// channel. Receive, Send and Load take a fresh mu from the native prover's
/// entropy instead (`GeneratorFolds`); this derivation remains for Bootstrap,
/// whose only shared value is its kind, so its mu is the same public constant
/// in every Bootstrap pair, and for research fixtures. A deterministic mu is
/// still fixed before rho, which is all the link's soundness uses; it hides
/// nothing, and a Bootstrap pair shares nothing private.
pub fn binding_mu(values: &[u128]) -> BigUint {
    let tag = values.iter().fold(0xcbf2_9ce4_8422_2325_u64, |h, v| {
        (h ^ (*v as u64) ^ ((*v >> 64) as u64)).wrapping_mul(0x0100_0000_01b3)
    });
    p256::scalar_below(&format!("binding-mu-{tag:016x}"), &nonnative::fq_modulus())
}

/// P's binding chain (`nonnative::binding_chain_linked`): the shared values
/// and mu in the first phase, the chain in the link phase, rho's and R's
/// 128-bit limbs the link's io. Returns the shared array.
fn p_binding(w: &mut Wiring<Fp>, gfam: usize, mu: &BigUint, values: &[u128]) -> usize {
    let first = w.arrays.len();
    let b =
        nonnative::binding_chain_linked(first, gfam, gfam, mu, values, (LINK_RHO_IO, LINK_R_IO));
    w.arrays.extend(b.arrays);
    w.tables.extend(b.tables);
    w.link.arrays.extend(b.link_arrays);
    w.link.tables.push(nonnative::LINK_RANGE_TABLE);
    w.link.io.extend(b.io);
    w.link.fill = Some(b.fill);
    w.link.io_values = Some(Box::new(|rho: &[u8; 32], r: &[u8; 32]| {
        let ([a, b], [c, d]) = (word_limbs(rho), word_limbs(r));
        [a, b, c, d].map(Fp::from_u128).to_vec()
    }));
    w.link.binding = Some((b.binding, 88));
    first + nonnative::BL_SHARED
}

/// S's binding chain, native: `acc_(r+1) = acc_r rho + v_r` from the mask
/// `acc_0 = mu`, ending at `acc_n = R`. The shared values v (the circuit's
/// shared array) and mu are first-phase cells; the chain is the link phase,
/// filled once rho is known; rho and R are the link's io (rho from the
/// transcript, R the link's value), so a chain that does not end at the
/// link's R fails. Returns the shared array.
fn native_binding(
    w: &mut Wiring<crate::verifier::Fq>,
    gfam: usize,
    mu: crate::verifier::Fq,
    values: &[u128],
) -> usize {
    use crate::verifier::Fq;
    let n = values.len();
    assert!(n > 0, "a chain over shared values");
    let rb = n.next_power_of_two().trailing_zeros() as usize;
    let nn = 1usize << rb;
    let one = Fq::ONE;
    let io_cell = |w: &mut Wiring<Fq>, name: &'static str, slot: usize| -> usize {
        let a = w.push(Array {
            name,
            family: gfam,
            rho: 0,
            r_count: 1,
            fixed: false,
            lookups: Vec::new(),
            widths: vec![255],
            rows: Vec::new(),
            values: vec![vec![Fq::ZERO]],
        });
        w.link.io.push((a, slot));
        a
    };
    let rho_a = io_cell(w, "binding rho", LINK_RHO_IO);
    let r_a = io_cell(w, "binding R", LINK_R_IO);
    let mu_a = w.push(Array {
        name: "binding mu",
        family: gfam,
        rho: 0,
        r_count: 1,
        fixed: false,
        lookups: Vec::new(),
        widths: vec![255],
        rows: Vec::new(),
        values: vec![vec![mu]],
    });
    let mut v = vec![Fq::ZERO; nn];
    for (r, x) in values.iter().enumerate() {
        v[r] = Fq::from_u128(*x);
    }
    let shared = w.push(Array {
        name: "binding native",
        family: gfam,
        rho: rb,
        r_count: n,
        fixed: false,
        lookups: Vec::new(),
        widths: vec![128],
        rows: Vec::new(),
        values: vec![v],
    });
    // The chain: instance r holds acc_(r+1).
    let vals = zeroize::Zeroizing::new(values.to_vec());
    let mu = zeroize::Zeroizing::new(mu);
    let chain = move |rho: Fq| -> Vec<Fq> {
        let mut acc = *mu;
        vals.iter()
            .map(|x| {
                acc = acc * rho + Fq::from_u128(*x);
                acc
            })
            .collect()
    };
    let acc_a = w.arrays.len();
    let at = |pick: &dyn Fn(usize) -> bool| -> Vec<Fq> {
        (0..nn)
            .map(|r| if pick(r) { one } else { Fq::ZERO })
            .collect()
    };
    let prev = plus(
        &link(
            mu_a,
            0,
            (0..nn).map(|r| (r == 0).then_some(0)).collect(),
            one,
        ),
        &link(
            acc_a,
            0,
            (0..nn).map(|r| (r >= 1 && r < n).then(|| r - 1)).collect(),
            one,
        ),
    );
    let step = [
        prev,
        link(rho_a, 0, vec![Some(0); nn], one),
        plus(
            &vec![crate::uniform::Term {
                src: crate::uniform::Src::Own(0),
                coef: at(&|r| r < n).into(),
            }],
            &link(
                shared,
                0,
                (0..nn).map(|r| (r < n).then_some(r)).collect(),
                -one,
            ),
        ),
    ];
    let ends_at_r = [
        plus(
            &vec![crate::uniform::Term {
                src: crate::uniform::Src::Own(0),
                coef: at(&|r| r == n - 1).into(),
            }],
            &link(
                r_a,
                0,
                (0..nn).map(|r| (r == n - 1).then_some(0)).collect(),
                -one,
            ),
        ),
        constant(vec![one; nn]),
        Vec::new(),
    ];
    let mut accs = vec![Fq::ZERO; nn];
    for (r, x) in chain(Fq::ZERO).into_iter().enumerate() {
        accs[r] = x;
    }
    let pushed = w.push(Array {
        name: "binding acc",
        family: gfam,
        rho: rb,
        r_count: n,
        fixed: false,
        lookups: Vec::new(),
        widths: vec![255],
        rows: vec![step, ends_at_r],
        values: vec![accs],
    });
    assert_eq!(pushed, acc_a, "the chain's own index");
    w.link.arrays.push(acc_a);
    w.link.fill = Some(Box::new(move |rho: &[u8; 32]| {
        chain(word_scalar(rho))
            .into_iter()
            .enumerate()
            .map(|(r, x)| (acc_a, 0, r, x))
            .collect()
    }));
    w.link.io_values = Some(Box::new(|rho: &[u8; 32], r: &[u8; 32]| {
        vec![word_scalar::<Fq>(rho), word_scalar::<Fq>(r)]
    }));
    w.link.binding = Some((vec![(acc_a, 0, n - 1)], 255));
    shared
}

/// Where S-recv's parts sit.
pub struct SRecvIdx {
    pub scalars: Vec<ScalarIdx<crate::verifier::Fq>>,
    pub shared: usize,
    pub perms: usize,
    pub values: usize,
    /// Pair i's kind coordinates begin at `kind_at + kind_stride(installed) * i`.
    pub kind_at: usize,
    /// Per pair, the shared index of its P proof's table commitment's limbs.
    pub tables: Vec<Option<usize>>,
    pub defer: DeferIdx<crate::verifier::Fq>,
}

/// S-recv in the uniform layout: for each incoming pair the P proof's points
/// side and the S proof's scalar side (with its io digest), the native
/// binding chain over every shared value, the fold of the verified S proofs'
/// matrix claims.
pub fn s_recv(gens: &PairGens, pairs: &[TracedPair]) -> (Wiring<crate::verifier::Fq>, SRecvIdx) {
    s_circuit(RECEIVE, gens, pairs)
}

/// S-send: S-recv's construction over the wallet's predecessor pair alone.
pub fn s_send(gens: &PairGens, pred: &TracedPair) -> (Wiring<crate::verifier::Fq>, SRecvIdx) {
    s_circuit(SEND, gens, std::slice::from_ref(pred))
}

/// An operation's S circuit (its kind `own_kind` public io) over the
/// incoming `pairs`; the S side has no own relation.
pub fn s_circuit(
    own_kind: usize,
    gens: &PairGens,
    pairs: &[TracedPair],
) -> (Wiring<crate::verifier::Fq>, SRecvIdx) {
    s_circuit_impl(
        Some(own_kind),
        None,
        &RecursiveInputs::new(gens, pairs),
        false,
        None,
        BENCHMARK_IDENTITY,
    )
}

/// Secondary half of the complete monetary backend. Receive's incoming slot
/// produces a total verdict and folds corrected matrix claims on this side.
#[cfg(test)]
pub fn s_operation(
    own_kind: usize,
    mode: Option<crate::control::Mode>,
    gens: &PairGens,
    pairs: &[TracedPair],
    generators: &GeneratorFolds,
) -> (Wiring<crate::verifier::Fq>, SRecvIdx) {
    RecursiveInputs::new(gens, pairs).secondary(Some(own_kind), mode, generators)
}

fn s_circuit_impl(
    own_kind: Option<usize>,
    mode: Option<crate::control::Mode>,
    inputs: &RecursiveInputs<'_>,
    total_incoming: bool,
    generators: Option<&GeneratorFolds>,
    identity: crate::points::IdentityPoints,
) -> (Wiring<crate::verifier::Fq>, SRecvIdx) {
    use crate::points::{PointsBuilder, SharedMap};
    use crate::verifier::Fq;
    use iroha_pasta::{Ep as Pallas, Eq as Vesta};
    let (gens, pairs) = (inputs.gens, inputs.pairs);
    // The absent ordinary kind selects Λ_archive, whose incoming slot is the signed
    // Receive or later Send head, selected by its verified kind bits.
    let archive = own_kind.is_none();
    let kinds = slot_kinds(gens, pairs, archive);
    let mut w = Wiring::<Fq>::sealed();
    let gfam = w.family(0, 1);
    let e_out = w.reserve();
    let e_v = w.reserve();
    let e_zero = constant_entries(&mut w, gfam, "zero word", &[vec![Fq::ZERO]]);
    let mut pool = Pool::new(Fq::from(NODE_DOMAIN));
    let installed = gens.defer_s.kinds.len();
    if let Some(kind) =
        own_kind.or((installed == crate::deferral::MAX_KINDS).then_some(ARCHIVE_SENT))
    {
        kind_pin_in(&mut w, gfam, installed, kind);
    }
    let (mut values, offsets) = binding_values(pairs);
    let kind_at = values.len();
    values.extend(kind_values(&kinds, gens.defer_p.kinds.len()));
    let mode_at = values.len();
    if let Some(mode) = mode {
        values.extend(mode.bits().map(u128::from));
    }
    // The P proofs' table commitments (as in the P circuit): each P proof's
    // wallet row is pinned to its own.
    let table_offs = table_values(pairs, &mut values);
    let generator_offsets = generators.map(|g| g.append_shared(&mut values));
    let incoming = total_incoming.then(|| inputs.incoming());
    let wire_at = values.len();
    if let Some(incoming) = incoming {
        values.extend(crate::proof_bytes::shared_words(&incoming.wire.bytes));
    }
    let verdict_at = values.len();
    if let Some(incoming) = incoming {
        values.extend(incoming.verdicts);
    }
    let mut pb = PointsBuilder::<Vesta>::new(&mut w, e_out, e_v, e_zero, identity);
    let mut proof_points = Vec::new();
    for (i, (pr, &(off_p, off_s, len_p))) in pairs.iter().zip(&offsets).enumerate() {
        let w = off_s + link_word_at(&pr.tr_s);
        let sm = SharedMap {
            base: off_p,
            other: Some([w, w + 1]),
            r: Some([off_p + len_p - 2, off_p + len_p - 1]),
        };
        let keys = slot_keys(
            gens.keys_p.as_ref(),
            kinds[i].1,
            kind_at + kind_stride(installed) * i,
        );
        if total_incoming && i == 1 {
            proof_points.push(pb.verify_keyed_total(
                &mut pool,
                &pr.shape_p,
                &gens.p,
                &pr.proof_p,
                &pr.claims_p,
                &pr.tr_p,
                sm,
                keys.as_ref(),
                table_offs[i],
            ));
        } else {
            proof_points.push(pb.verify_keyed(
                &mut pool,
                &pr.shape_p,
                &gens.p,
                &pr.proof_p,
                &pr.claims_p,
                &pr.tr_p,
                sm,
                keys.as_ref(),
                table_offs[i],
            ));
        }
    }
    let generator_equalities = generators.map(|g| {
        let token = pb.generator_fold(
            &mut pool,
            &gens.p,
            &g.p,
            &g.tp,
            generator_offsets.unwrap().0,
        );
        (0..2)
            .map(|slot| {
                pb.generator_source_equals_proof(
                    &token,
                    2 * slot,
                    &proof_points[slot % pairs.len()],
                )
            })
            .collect::<Vec<_>>()
    });
    let mu = generators.map_or_else(
        || {
            Option::<crate::verifier::Fq>::from(crate::verifier::Fq::from_repr(
                nonnative::fq_bytes(&binding_mu(&values)),
            ))
            .expect("mu below q")
        },
        |g| *g.mu,
    );
    let shared = native_binding(&mut w, gfam, mu, &values);
    if generators.is_some() || (archive && installed == crate::deferral::MAX_KINDS) {
        bind_mode_io(&mut w, gfam, mode.map(|m| (m, shared, mode_at)));
    }
    let n_sh = 1usize << w.arrays[shared].rho;
    w.set_export(e_v, shared, vec![own(0, n_sh)]);
    let _table = endo_table(&mut w, gfam);
    let mut scalars = Vec::new();
    for (i, (pr, &(_, off_s, _))) in pairs.iter().zip(&offsets).enumerate() {
        let ch2: Vec<Fq> = pr
            .tr_s
            .circuit
            .as_ref()
            .map_or(vec![Fq::ZERO; 2], |c| c.phase2.clone());
        let kind = &gens.defer_s.kinds[kinds[i].0];
        let evals = |rx: &[Fq], ry: &[Fq]| (kind.eval)(&ch2, rx, ry);
        scalars.push(scalar_into::<Pallas>(
            &mut w,
            gfam,
            shared,
            off_s,
            &pr.shape_s,
            &pr.inst_s,
            &pr.proof_s,
            &pr.claims_s,
            &pr.tr_s,
            &evals,
        ));
    }
    let items: Vec<IoDigest<Fq>> = pairs
        .iter()
        .zip(&offsets)
        .zip(&scalars)
        .flat_map(|((pr, &(_, off_s, _)), sc)| {
            let mut v = vec![IoDigest {
                io: &pr.inst_s.io,
                limb: io_limb(&pr.tr_s, off_s),
                fold: sc.io,
                slots: (0..pr.inst_s.io.len()).collect(),
            }];
            if pr
                .tr_s
                .circuit
                .as_ref()
                .is_some_and(|c| c.late_digest.is_some())
            {
                v.push(IoDigest {
                    io: &pr.proof_s.late,
                    limb: late_limb(&pr.tr_s, &pr.claims_s, off_s),
                    fold: sc.io,
                    slots: pr.tr_s.circuit.as_ref().unwrap().late_slots.clone(),
                });
            }
            v
        })
        .collect();
    for (pr, sc) in pairs.iter().zip(&scalars) {
        assert_io_bound(&pr.inst_s, &pr.tr_s, &items, sc.io, false);
    }
    io_digests(&mut w, &mut pool, gfam, e_out, e_zero, shared, &items);
    if archive {
        pin_receiver_secondary_projection(&mut w, gfam, &pairs[1].inst_s, scalars[1].io);
    }
    let proofs: Vec<_> = pairs
        .iter()
        .zip(&scalars)
        .map(|(pr, sc)| (&pr.shape_s, &pr.inst_s, &pr.tr_s, sc, &pr.acc_s))
        .collect();
    let benchmark_mask: Vec<crate::verifier::Fq>;
    let matrix_mask: &[crate::verifier::Fq] = match generators {
        Some(g) => &g.matrix_mask_s[..],
        None => {
            benchmark_mask = benchmark_matrix_fold_mask(SECONDARY_MATRIX_MASK, gens.defer_s.n());
            &benchmark_mask
        }
    };
    let defer = defer_into_mode::<Pallas>(
        &mut w,
        gfam,
        &gens.defer_s,
        &proofs,
        &kinds,
        (shared, kind_at),
        matrix_mask,
        incoming.map(|v| v.secondary_matrix),
    );
    let linked: Vec<(bool, usize)> = pairs
        .iter()
        .zip(&scalars)
        .map(|(pr, sc)| (has_link_io(&pr.tr_s), sc.io))
        .collect();
    link_ties(&mut w, defer.fold.values, &linked, &offsets, shared, false);
    let perms = pool.len();
    let mut rng = SpikeRng::new(b"s-recv pool");
    let _pidx = pool.build(&mut w, e_out, &mut rng);
    let points = pb.build(&mut w, gfam, shared, true);
    if let Some(g) = generators {
        let inherited = generator_integration::scalar_bind(
            &mut w,
            gfam,
            shared,
            generator_offsets.unwrap().1,
            &g.s,
            &g.ts,
            &scalars,
            total_incoming,
        );
        for (slot, equality) in generator_equalities.as_ref().unwrap().iter().enumerate() {
            let port = equality.validity(&points);
            if total_incoming && slot == 1 {
                bind_verdict(
                    &mut w,
                    gfam,
                    VerifierCell {
                        array: port.0,
                        cell: port.1,
                        instance: port.2,
                    },
                    shared,
                    verdict_at + 4,
                );
            } else {
                generator_integration::require_true(&mut w, gfam, port);
            }
        }
        if let Some(bit) = inherited {
            bind_verdict(&mut w, gfam, bit, shared, verdict_at + 7);
        }
    }
    if let Some(wire) = incoming.map(|v| &v.wire) {
        let token = &proof_points[1];
        let (array, cell, instance) = token.validity(&points);
        bind_verdict(
            &mut w,
            gfam,
            VerifierCell {
                array,
                cell,
                instance,
            },
            shared,
            verdict_at,
        );
        bind_verdict(
            &mut w,
            gfam,
            defer.incoming_validity.expect("corrected S claim"),
            shared,
            verdict_at + 3,
        );
        let bytes = crate::proof_bytes::append_shared(&mut w, gfam, &wire.bytes, shared, wire_at);
        let selected = incoming_codec::select(
            &mut w, gfam, &bytes, wire, &pairs[1], shared, verdict_at, false,
        );
        bind_proof_points(
            &mut w,
            gfam,
            &selected,
            wire.primary,
            &pairs[1].proof_p,
            token,
            &points,
        );
        bind_proof_scalars::<Pallas>(
            &mut w,
            gfam,
            &selected,
            wire.secondary,
            &pairs[1].proof_s,
            &pairs[1].tr_s,
            &scalars[1],
            shared,
            offsets[1].1,
        );
    }
    let mut seen = std::collections::HashSet::new();
    w.tables.retain(|(_, t)| seen.insert(*t));
    (
        w,
        SRecvIdx {
            scalars,
            shared,
            perms,
            values: values.len(),
            kind_at,
            tables: table_offs,
            defer,
        },
    )
}

/// Where a Bootstrap circuit's parts sit.
pub struct BootIdx {
    /// Bootstrap's own relation (P only).
    #[cfg(test)]
    pub own: Option<OwnIdx>,
    /// The kind bits' pinned cells (their io array is the one before).
    pub kind_pin: usize,
    /// The empty claim's pinned cells (its late io array is the one before).
    pub empty: usize,
}

/// Bootstrap's shared values: its own kind, so that the pair binding has a
/// chain (a Bootstrap pair verifies no proof, so nothing else crosses).
fn boot_values() -> Vec<u128> {
    vec![BOOTSTRAP as u128]
}

/// Exact authenticated Bootstrap, including the root/issuer chain, initial
/// future Core, signed receipt and issuer-certified omitted payment table row.
pub fn p_boot(gens: &PairGens, key: &WalletKey) -> (Wiring<Fp>, BootIdx) {
    let (context, input) = crate::bootstrap::fixture(key, &gens.p);
    p_boot_from_inputs(gens, &context, &input).expect("valid Bootstrap fixture")
}

pub fn p_boot_from_inputs(
    gens: &PairGens,
    context: &crate::bootstrap::Context,
    input: &crate::bootstrap::Inputs,
) -> Result<(Wiring<Fp>, BootIdx), &'static str> {
    let prepared = crate::bootstrap::prepare(context, input)?;
    let (mut w, gfam) = (prepared.wiring, prepared.gfam);
    let (_, pin) = kind_pin_in(&mut w, gfam, gens.defer_p.kinds.len(), BOOTSTRAP);
    bind_mode_io(&mut w, gfam, None);
    let values = boot_values();
    // Bootstrap's pair mask is deterministic: binding_mu([BOOTSTRAP]), one
    // public constant fixed before rho (see `binding_mu`).
    let _ = p_binding(&mut w, gfam, &binding_mu(&values), &values);
    let (_, empty) =
        crate::deferral::expose_constant(&mut w, gfam, &gens.defer_p.empty_claim(), LATE_IO);
    generator_integration::expose_empty(&mut w, gfam, &gens.p);
    let mut seen = std::collections::HashSet::new();
    w.tables.retain(|(_, t)| seen.insert(*t));
    Ok((
        w,
        BootIdx {
            #[cfg(test)]
            own: None,
            kind_pin: pin,
            empty,
        },
    ))
}

/// The bit table {0, 1} (S-boot's one lookup table).
pub const BIT_TABLE: u32 = 5;

/// Bootstrap's S circuit: its kind as public io, the pair binding and the
/// empty claim on the S polynomial as late io (the S side has no own
/// relation, and Bootstrap verifies no proof). Its kind bits are also looked
/// up in the bit table: with a LogUp table its transcript squeezes the
/// second-phase challenges as every S circuit's does, which a verifier slot
/// of any kind replays.
pub fn s_boot(gens: &PairGens) -> (Wiring<crate::verifier::Fq>, BootIdx) {
    use crate::verifier::Fq;
    let mut w = Wiring::<Fq>::sealed();
    let gfam = w.family(0, 1);
    let (_, pin) = kind_pin_in(&mut w, gfam, gens.defer_p.kinds.len(), BOOTSTRAP);
    bind_mode_io(&mut w, gfam, None);
    let bits = w.push(Array {
        name: "bit table",
        family: gfam,
        rho: 1,
        r_count: 2,
        fixed: true,
        lookups: Vec::new(),
        widths: vec![1],
        rows: Vec::new(),
        values: vec![vec![Fq::ZERO, Fq::ONE]],
    });
    w.tables.push((bits, BIT_TABLE));
    w.arrays[pin].lookups.push((BIT_TABLE, vec![own(0, 2)]));
    let values = boot_values();
    // The same deterministic public Bootstrap mask as P-boot's (`binding_mu`).
    let mu = Option::<Fq>::from(Fq::from_repr(nonnative::fq_bytes(&binding_mu(&values))))
        .expect("mu below q");
    let _ = native_binding(&mut w, gfam, mu, &values);
    let (_, empty) =
        crate::deferral::expose_constant(&mut w, gfam, &gens.defer_s.empty_claim(), LATE_IO);
    generator_integration::expose_empty(&mut w, gfam, &gens.s);
    (
        w,
        BootIdx {
            #[cfg(test)]
            own: None,
            kind_pin: pin,
            empty,
        },
    )
}
