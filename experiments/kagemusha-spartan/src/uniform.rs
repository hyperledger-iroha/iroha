//! Stage A2, step 1: uniform relations, and the RP57 permutation as round
//! arrays.
//!
//! A circuit is a set of arrays. An array is a small template (R1CS rows over
//! local cells) repeated over instances `i = p * 2^rho + r`; the arrays of one
//! family share the `p` range. A template term reads the constant 1, a cell of
//! its own instance, or a cell of instance `(p, map[r])` of another array of
//! its family (a link; `None` switches the term off for that `r`). A term's
//! coefficient may depend on `r` (round constants).
//!
//! Every (array, cell) is an aligned power-of-two block of the witness and
//! every template row an aligned block of constraints, so each instance bit
//! lands on one index bit. A matrix MLE term then factors into the fixed bits,
//! a product over `p`'s bits and a sum over `r`: the verifier evaluates
//! `A~, B~, C~` in O(terms * 2^rho + bits), and the prover computes `Az, Bz, Cz`
//! and `M(r_x, .)` from the templates without building any matrix.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::{Add, Mul, Sub};
use std::sync::OnceLock;

use ff::Field;
use iroha_pasta::PastaField;
use iroha_pasta::poseidon::{PoseidonField, permute_with};
use rayon::prelude::*;

use crate::fs::{Scalar, SpikeRng};
use crate::kern::Cells;
use crate::r1cs::{Circuit, Instance, Rel, RowFill, Shape, Witness};
use crate::sparse::{Assembly, SLc};

/// How the prover reads each template row: as the array declares it, or as
/// the LogUp, copy-entry or challenge row [`UniformCircuit::symbolic_rows`]
/// writes in its place. [`UniformCircuit::sym_lin`] resolves a row's terms
/// on use, borrowing every coefficient and map from the circuit.
#[derive(Clone, Copy, Debug)]
enum RowKind {
    Plain,
    /// The array's lookup `j` (its helper cell `first_cell + j`).
    Lookup(usize, usize),
    /// The multiplicity/helper row of `tables[index]`.
    Table(usize),
    /// The entry row of `exports[index]`.
    Export(usize),
    /// `ch_rows[index]`.
    Challenge(usize),
}

/// Per array and template row, its [`RowKind`].
type SymbolicRows = Vec<Vec<RowKind>>;

/// The `len` values `value(i)` as their maximal nonzero runs and their
/// literals ([`FixedValues::compact`] without a dense copy first).
fn fixed_runs<F: Scalar>(len: usize, value: impl Fn(usize) -> F) -> FixedValues<F> {
    let mut spans = Vec::new();
    let mut literals = Vec::new();
    let mut at = 0;
    while at < len {
        let mut v = value(at);
        if bool::from(v.is_zero()) {
            at += 1;
            continue;
        }
        let start = at;
        while !bool::from(v.is_zero()) {
            literals.push(v);
            at += 1;
            if at == len {
                break;
            }
            v = value(at);
        }
        spans.push(fixed_values::LiteralSpan {
            start,
            offset: literals.len() - (at - start),
            len: at - start,
        });
    }
    FixedValues::Runs {
        len,
        spans: spans.into_boxed_slice(),
        literals: literals.into_boxed_slice(),
    }
}

/// Term `t` of a compressed tuple row: `alpha - (id + 1)`, then the tuple's
/// terms by powers of beta.
fn tuple_term<F: Copy>(t: usize, tid: u32, tuple: &[Lin<F>]) -> (TermView<'_, F>, Factor) {
    if t == 0 {
        return (
            TermView::ones(SrcView::One),
            Factor::AlphaMinus(tid as u64 + 1),
        );
    }
    let mut at = t - 1;
    for (k, lin) in tuple.iter().enumerate() {
        if at < lin.len() {
            return (TermView::of(&lin[at]), Factor::NegBeta(k + 1));
        }
        at -= lin.len();
    }
    unreachable!("a term of the tuple row")
}

/// A template term as the prover reads it: its coefficients per `r` are the
/// circuit's own (or all ones), a link's map is the circuit's own (or the
/// identity).
#[derive(Clone, Copy)]
struct TermView<'a, F> {
    src: SrcView<'a>,
    coef: CoefView<'a, F>,
}

#[derive(Clone, Copy)]
enum SrcView<'a> {
    One,
    Own(usize),
    Link {
        array: usize,
        cell: usize,
        map: MapView<'a>,
    },
    All {
        array: usize,
        cell: usize,
    },
}

#[derive(Clone, Copy)]
enum CoefView<'a, F> {
    Slice(&'a [F]),
    Ones,
}

#[derive(Clone, Copy)]
enum MapView<'a> {
    Slice(&'a [Option<usize>]),
    /// A packed circuit's own map ([`packed_templates`]).
    Packed(&'a [u32]),
    Identity,
}

impl<'a, F: Copy> TermView<'a, F> {
    fn of(t: &'a Term<F>) -> Self {
        let src = match &t.src {
            Src::One => SrcView::One,
            Src::Own(k) => SrcView::Own(*k),
            Src::Link { array, cell, map } => SrcView::Link {
                array: *array,
                cell: *cell,
                map: MapView::Slice(map),
            },
            Src::All { array, cell } => SrcView::All {
                array: *array,
                cell: *cell,
            },
        };
        TermView {
            src,
            coef: CoefView::Slice(&t.coef),
        }
    }
    fn ones(src: SrcView<'a>) -> Self {
        TermView {
            src,
            coef: CoefView::Ones,
        }
    }
}

impl<F: Field> CoefView<'_, F> {
    #[inline]
    fn at(self, r: usize) -> F {
        match self {
            CoefView::Slice(c) => c[r],
            CoefView::Ones => F::ONE,
        }
    }
}

impl MapView<'_> {
    #[inline]
    fn at(self, r: usize) -> Option<usize> {
        match self {
            MapView::Slice(m) => m[r],
            MapView::Packed(m) => packed_templates::map_entry(m[r]),
            MapView::Identity => Some(r),
        }
    }
    /// The reads of a map over a reading array of `n` slots.
    fn len(self, n: usize) -> usize {
        match self {
            MapView::Slice(m) => m.len(),
            MapView::Packed(m) => m.len(),
            MapView::Identity => n,
        }
    }
}

/// Where a template term reads from.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Src {
    One,
    Own(usize),
    /// Cell `cell` of instance `(p, map[r])` of `array` (same family).
    Link {
        array: usize,
        cell: usize,
        map: Vec<Option<usize>>,
    },
    /// The sum of cell `cell` over every instance of `array` (the LogUp sum row).
    All {
        array: usize,
        cell: usize,
    },
}

#[derive(Clone, Debug)]
pub struct Term<F> {
    pub src: Src,
    /// Coefficient per `r` (length `2^rho` of the reading array).
    pub coef: Coefficients<F>,
}

#[path = "coefficients.rs"]
mod coefficients;
pub use coefficients::Coefficients;

pub type Lin<F> = Vec<Term<F>>;

pub struct Array<F> {
    pub name: &'static str,
    pub family: usize,
    pub rho: usize,
    /// Instances use `r < r_count`; the rest of the `2^rho` slots are absent.
    pub r_count: usize,
    /// A constant column: public values in the trailing fixed rows, committed
    /// in the verification key, with no template rows of its own.
    pub fixed: bool,
    /// LogUp lookups per instance: (table id, tuple). The builder adds one
    /// second-phase helper cell and one row per lookup.
    pub lookups: Vec<(u32, Vec<Lin<F>>)>,
    pub widths: Vec<u16>,
    /// Template rows `(A, B, C)`.
    pub rows: Vec<[Lin<F>; 3]>,
    /// `values[cell][instance]`.
    pub values: Vec<Vec<F>>,
}

impl<F> Array<F> {
    pub fn cells(&self) -> usize {
        self.widths.len()
    }
}

/// Table ids of copy tuples (an address and `k` values: `COPY_TABLE + 1 + k`)
/// sit above every fixed table's id.
pub const COPY_TABLE: u32 = 1 << 20;

/// A copy-table entry site: `array` exports `tuple` (linear combinations in
/// its own frame) at every present instance, each at its own address.
pub struct Export<F> {
    pub array: usize,
    pub tuple: Vec<Lin<F>>,
}

/// A copy-table read site: slot `i` of `array` reads `tuple` from the entry
/// `from[i] = (export, instance)`. `None` switches the read off; that is
/// decided per r (every present p of an r reads, or none does).
pub struct Import<F> {
    pub array: usize,
    pub tuple: Vec<Lin<F>>,
    pub from: Vec<Option<(usize, usize)>>,
}

/// The copy argument's sites: values exported to the copy table and values
/// read from it. Each entry's address sits in a preprocessed index column
/// (a constant column committed in the verification key), so a read names
/// its entry and the prover never chooses an address.
pub struct Copies<F> {
    /// Independent private product gates; each tuple names an array's a,b,c
    /// cells. The prover refreshes these with its fresh proof entropy.
    pub product_masks: Vec<(usize, [usize; 3])>,

    pub exports: Vec<Export<F>>,
    pub imports: Vec<Import<F>>,
    /// Second-phase rows over the LogUp challenges (the deferred matrix
    /// claims' fold).
    pub challenge: ChallengeRows<F>,
    /// Arrays in z's public half: (array, io index of its instance 0). A
    /// one-cell array of the global family; its block sits at the io indices
    /// `offset..offset + 2^rho` (offset aligned to `2^rho`), so rows read
    /// public inputs through ordinary links.
    pub io_arrays: Vec<(usize, usize)>,
    /// Late io: (io index, source array, cell, instance) per value, in proof
    /// order. The prover fills these after the second-phase challenges.
    pub late_io: Vec<(usize, usize, usize, usize)>,
    /// The link phase (cells that follow the pair link's rho).
    pub link: LinkPhase<F>,
    /// The wallet row: (array, io index of its commitment's four limbs). The
    /// array (one wallet's constants, its key's comb tables) gets the last
    /// row to itself, cell `k` instance `i` at column `k 2^m + i` whatever
    /// the circuit, so the row's unblinded commitment depends on the wallet
    /// alone; it is a fixed row whose commitment the instance names.
    pub wallet: Option<(usize, usize)>,
}

impl<F> Default for Copies<F> {
    fn default() -> Self {
        Copies {
            product_masks: Vec::new(),
            exports: Vec::new(),
            imports: Vec::new(),
            challenge: ChallengeRows::default(),
            io_arrays: Vec::new(),
            late_io: Vec::new(),
            link: LinkPhase::default(),
            wallet: None,
        }
    }
}

/// The values of a builder's link-phase cells once the pair link's rho (its
/// 32-byte word) is known: (array, cell, instance, value).
pub type LinkFill<F> = Box<dyn Fn(&[u8; 32]) -> Vec<(usize, usize, usize, F)> + Send + Sync>;

/// The link's io values from rho and R, one per link io array (in order).
pub type LinkIo<F> = Box<dyn Fn(&[u8; 32], &[u8; 32]) -> Vec<F> + Send + Sync>;

/// A builder's link phase: whole arrays whose values follow the pair link's
/// rho, committed after the link's word and before the second-phase
/// challenges (with the chunk arrays their lookups move into); tables that
/// only link-phase cells read (their multiplicities, counted after the fill,
/// are link-phase cells too); the fill; the link's io (one-cell arrays in z's
/// public half, past the header's io, whose values prover and verifier both
/// take from rho and R); and the cells of the circuit's binding value R.
pub struct LinkPhase<F> {
    pub arrays: Vec<usize>,
    pub tables: Vec<u32>,
    pub fill: Option<LinkFill<F>>,
    /// (array, io index of its instance 0), as `io_arrays`.
    pub io: Vec<(usize, usize)>,
    pub io_values: Option<LinkIo<F>>,
    /// R's limbs as cells (array, cell, instance), low limb first, and the
    /// limb width in bits.
    pub binding: Option<(Vec<(usize, usize, usize)>, u32)>,
}

impl<F> Default for LinkPhase<F> {
    fn default() -> Self {
        LinkPhase {
            arrays: Vec::new(),
            tables: Vec::new(),
            fill: None,
            io: Vec::new(),
            io_values: None,
            binding: None,
        }
    }
}

/// The values of a builder's second-phase cells for challenges `(alpha,
/// beta)`: (array, cell, instance, value).
pub type ChallengeFill<F> = Box<dyn Fn(&[F]) -> Vec<(usize, usize, usize, F)> + Send + Sync>;

/// Second-phase relations a builder declares over the LogUp challenges:
/// template rows whose terms carry a challenge factor, and the cells those
/// rows define, which `fill` computes once the challenges are known. Inputs
/// are fixed before the LogUp challenges, apart from strictly later instances
/// of the same output in a backwards triangular recurrence.
pub struct ChallengeRows<F> {
    /// (array, row): the row's A, B and C over (term, factor).
    pub rows: Vec<(usize, [Vec<(Term<F>, Factor)>; 3])>,
    /// Second-phase cells, (array, cell).
    pub cells: Vec<(usize, usize)>,
    pub fill: Option<ChallengeFill<F>>,
}

impl<F> Default for ChallengeRows<F> {
    fn default() -> Self {
        ChallengeRows {
            rows: Vec::new(),
            cells: Vec::new(),
            fill: None,
        }
    }
}

/// An aligned witness block: instance `i` sits at
/// `base + (i mod 2^lo) + ((i >> lo) << hi)`.
#[derive(Clone, Debug)]
struct Block {
    base: usize,
    lo: usize,
    hi: usize,
}

impl Block {
    fn index(&self, i: usize) -> usize {
        self.base + self.offset(i)
    }
    /// Place instance bits at their witness-index positions, without the base.
    fn offset(&self, i: usize) -> usize {
        (i & ((1 << self.lo) - 1)) + ((i >> self.lo) << self.hi)
    }
    /// The witness-index bit holding instance bit `t`.
    fn wbit(&self, t: usize) -> usize {
        if t < self.lo {
            t
        } else {
            self.hi + (t - self.lo)
        }
    }
}

/// A template term that reads a cell block, as the prover's gather sees it
/// (compact: one per template term).
#[derive(Clone, Copy)]
struct Reader {
    array: u32,
    row: u32,
    term: u32,
    mat: u8,
}

impl Reader {
    fn new(array: usize, row: usize, mat: usize, term: usize) -> Self {
        let small = |v: usize| u32::try_from(v).expect("a template index");
        Reader {
            array: small(array),
            row: small(row),
            term: small(term),
            mat: mat as u8,
        }
    }
    /// `(array, row, matrix, term)`.
    fn at(self) -> (usize, usize, usize, usize) {
        (
            self.array as usize,
            self.row as usize,
            self.mat as usize,
            self.term as usize,
        )
    }
}

/// What a verifier of a circuit's proofs depends on besides its key: the
/// constraint variables, the Hyrax rows, the first phase's rows (the
/// transcript absorbs them before the second-phase challenges) and the
/// trailing fixed rows (constants from the key). Two circuits with one layout
/// (and one io length and column count) have verifiers of one structure, so a
/// verifier slot can take a proof of either: Send and Receive share one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    pub sx: usize,
    pub row_bits: usize,
    pub p1: usize,
    /// The link phase's rows (after the first phase's).
    pub pl: usize,
    pub fixed: usize,
}

pub struct UniformCircuit<F> {
    /// Imported immutable verifier-only programs have no private construction
    /// arrays. Their authenticated challenge metadata accompanies the tape.
    verifier_only: Option<(usize, (usize, usize))>,
    pub label: &'static str,
    pub arrays: Vec<Array<F>>,
    /// The arrays' template rows and lookup tuples once packed
    /// ([`Self::build_packed_rows_grouped_with_release`]): the arrays then
    /// hold none, and every reader takes them from here.
    packed: Option<packed_templates::PackedTemplates<F>>,
    /// log2 of each family's `p` range, and its used count (`p < count`).
    pub pi: Vec<usize>,
    pub counts: Vec<usize>,
    pub shape: Shape,
    pub io_len: usize,
    pub constraints: usize,
    /// Logical cells of independent product-mask instances, before placement.
    product_masks: Vec<(usize, [usize; 3], usize)>,
    row_base: Vec<Vec<usize>>,
    blocks: Vec<Vec<Block>>,
    bounds: Vec<usize>,
    /// The public placement of the witness half, a bit per cell (row major):
    /// set at every present cell `build_rows` places, the only cells the build
    /// and the prover's writers address. Empty for an imported program.
    presence: Vec<u64>,
    /// Trailing fixed rows and their values (row major).
    fixed_rows: usize,
    fixed_values: FixedValues<F>,
    /// The wallet row (the last fixed row) and its commitment's io index.
    wallet_rows: usize,
    wallet_io: Option<usize>,
    /// Second-phase cells (LogUp helpers), per array and cell.
    phase2: Vec<Vec<bool>>,
    /// Arrays with lookups: (array, first helper cell, first lookup row).
    lookup_arrays: Vec<(usize, usize, usize)>,
    /// Tables: (values array, table id, multiplicity/helper array).
    tables: Vec<(usize, u32, usize)>,
    /// Builder rows over the challenges: (array, row, the row), and the
    /// fill of the cells they define.
    ch_rows: Vec<(usize, usize, [Vec<(Term<F>, Factor)>; 3])>,
    ch_fill: Option<ChallengeFill<F>>,
    /// Arrays in z's public half, and the late io's sources.
    io_arrays: Vec<(usize, usize)>,
    late_io: Vec<(usize, usize, usize, usize)>,
    /// Copy-table entry sites: (exporting array, entry array holding the
    /// multiplicity and helper cells, table id, tuple in the entry array's
    /// frame, address first).
    exports: Vec<(usize, usize, u32, Vec<Lin<F>>)>,
    /// Lookups switched off for some r (copy reads): (array, lookup) -> the
    /// right-hand side per r (1 reads, 0 off).
    lookup_mask: HashMap<(usize, usize), Vec<F>>,
    /// Copy reads switched off per instance: (array, lookup) -> their mask
    /// column (index array, cell), the right-hand side.
    lookup_mask_col: HashMap<(usize, usize), (usize, usize)>,
    /// The copy sites as declared (the sparse form wires them directly) and
    /// the index columns per site array.
    copy_exports: Vec<(usize, Vec<Lin<F>>)>,
    copy_imports: Vec<(usize, Vec<Lin<F>>, Vec<Option<(usize, usize)>>)>,
    index_arrays: Vec<(usize, usize)>,
    /// Hyrax rows of the first phase.
    p1_rows: usize,
    /// Rows of the link phase (after the first phase's).
    pl_rows: usize,
    /// Second-phase rows in use (after the link phase's).
    p2_rows: usize,
    /// The link phase: its tables (multiplicities counted after the fill),
    /// the fill, the link's io arrays and their values, and R's limb cells.
    link_tables: Vec<u32>,
    link_fill: Option<LinkFill<F>>,
    link_io: Vec<(usize, usize)>,
    link_io_values: Option<LinkIo<F>>,
    link_binding: Option<(Vec<(usize, usize, usize)>, u32)>,
    /// Which r of each array are instances: `(sigma, inner, outer)`, r
    /// present when `r mod 2^sigma < inner` and `r >> sigma < outer` (a chunk
    /// array's `r = j 2^sigma + s` is chunk j of instance s; other arrays
    /// have outer 1).
    rfield: Vec<(usize, usize, usize)>,
    /// Cells moved into chunk arrays: (chunk array, cell, chunk index).
    moved: Vec<Vec<Option<(usize, usize, usize)>>>,
    /// Arrays of split families: (the clone with the instances p >= 2^k, the
    /// slot shift).
    pub(crate) split_of: Vec<Option<(usize, usize)>>,
    /// The prover's gather of `Az, Bz, Cz`, built on first use.
    gather: OnceLock<Vec<GatherJob>>,
    /// The kind of every template row (LogUp rows over their challenge
    /// factors), built on first use: the prover's kernels read the rows'
    /// terms with the factors' values instead of instantiating every row per
    /// proof, and borrow their coefficients instead of cloning them.
    symbolic: OnceLock<SymbolicRows>,
    /// Template readers of every cell block (the gather of `M(r_x, .)`),
    /// built on first use.
    readers: OnceLock<Readers>,
    /// The placed blocks of `M(r_x, .)` with a bound on their flat plans'
    /// bytes, built on first use; each proof builds the plans themselves a
    /// group of blocks at a time ([`M_PLAN_GROUP`]).
    m_plans: OnceLock<Vec<MBlock>>,
    /// The matrix evaluation compiled to a straight-line program, built on
    /// first use.
    plan: OnceLock<Tape<F>>,
    /// An installed program's tape instead ([`mounted_tape`]): it can leave
    /// memory between its uses.
    mounted: Option<mounted_tape::Mounted<F>>,
}

#[path = "logup_phases.rs"]
mod logup_phases;
#[path = "mounted_tape.rs"]
mod mounted_tape;
pub(crate) use mounted_tape::Restore as TapeRestore;
#[path = "oblivious_histogram.rs"]
mod oblivious_histogram;
#[path = "packed_templates.rs"]
mod packed_templates;
pub(crate) use packed_templates::PackedTemplates;

/// A build's arrays' template rows and lookups: in the arrays themselves,
/// or (a sealed build) packed, with whatever a stage has added since still
/// in the array. A stage that rewrites an array's templates takes them back
/// into the builder's form for that array alone and seals it again; a stage
/// that reads them takes a copy of one array's at a time.
struct Sealed<F>(Option<PackedTemplates<F>>);

impl<F: Scalar> Sealed<F> {
    fn rows_len(&self, arrays: &[Array<F>], a: usize) -> usize {
        self.0.as_ref().map_or(0, |packed| packed.rows(a)) + arrays[a].rows.len()
    }

    fn lookups_len(&self, arrays: &[Array<F>], a: usize) -> usize {
        self.0.as_ref().map_or(0, |packed| packed.lookups(a)) + arrays[a].lookups.len()
    }

    /// Array `a`'s rows in the builder's form.
    fn rows_of<'a>(&self, arrays: &'a [Array<F>], a: usize) -> std::borrow::Cow<'a, [[Lin<F>; 3]]> {
        match &self.0 {
            Some(packed) if packed.rows(a) > 0 => {
                let mut rows = packed.rows_of(a);
                rows.extend(arrays[a].rows.iter().cloned());
                std::borrow::Cow::Owned(rows)
            }
            _ => std::borrow::Cow::Borrowed(&arrays[a].rows),
        }
    }

    /// Array `a`'s lookups in the builder's form.
    fn lookups_of<'a>(
        &self,
        arrays: &'a [Array<F>],
        a: usize,
    ) -> std::borrow::Cow<'a, [(u32, Vec<Lin<F>>)]> {
        match &self.0 {
            Some(packed) if packed.lookups(a) > 0 => {
                let mut lookups = packed.lookups_of(a);
                lookups.extend(arrays[a].lookups.iter().cloned());
                std::borrow::Cow::Owned(lookups)
            }
            _ => std::borrow::Cow::Borrowed(&arrays[a].lookups),
        }
    }

    /// Every term of array `a`'s rows and lookup tuples.
    fn for_each_term(&self, arrays: &[Array<F>], a: usize, f: &mut dyn FnMut(TermView<'_, F>)) {
        if let Some(packed) = &self.0 {
            packed.for_each_term(a, f);
        }
        let tuples = arrays[a].lookups.iter().flat_map(|(_, tuple)| tuple);
        for term in arrays[a].rows.iter().flatten().chain(tuples).flatten() {
            f(TermView::of(term));
        }
    }

    /// Whether a row of array `a` links to or sums over another array that
    /// `hit` names.
    fn rows_read(&self, arrays: &[Array<F>], a: usize, hit: &dyn Fn(usize) -> bool) -> bool {
        self.0
            .as_ref()
            .is_some_and(|packed| packed.rows_read(a, hit))
            || arrays[a].rows.iter().flatten().flatten().any(|term| {
                matches!(term.src, Src::Link { array, .. } | Src::All { array, .. }
                    if array != a && hit(array))
            })
    }

    /// Per lookup of array `a`: its table and, when every combination of
    /// its tuple is one own cell with unit coefficients, those cells.
    fn chunk_candidates(&self, arrays: &[Array<F>], a: usize) -> Vec<(u32, Option<Vec<usize>>)> {
        let single = |lin: &Lin<F>| -> Option<usize> {
            match lin.as_slice() {
                [
                    Term {
                        src: Src::Own(k),
                        coef,
                    },
                ] if coef.iter().all(|c| *c == F::ONE) => Some(*k),
                _ => None,
            }
        };
        let mut candidates = self
            .0
            .as_ref()
            .map_or_else(Vec::new, |packed| packed.chunk_candidates(a));
        candidates.extend(
            arrays[a]
                .lookups
                .iter()
                .map(|(tid, tuple)| (*tid, tuple.iter().map(single).collect())),
        );
        candidates
    }

    /// Drops the lookups of array `a` that `removed` marks (in the order of
    /// [`Self::chunk_candidates`]), keeping the others in order.
    fn retain_lookups(&mut self, arrays: &mut [Array<F>], a: usize, removed: &[bool]) {
        let packed = self.0.as_ref().map_or(0, |packed| packed.lookups(a));
        if let Some(templates) = &mut self.0 {
            templates.retain_lookups(a, &removed[..packed]);
        }
        let mut index = packed;
        arrays[a].lookups.retain(|_| {
            let keep = !removed[index];
            index += 1;
            keep
        });
    }

    /// Array `a`'s templates back in the array, in the builder's form.
    fn unseal(&mut self, arrays: &mut [Array<F>], a: usize) {
        if let Some(packed) = &mut self.0 {
            packed.unseal(a, &mut arrays[a]);
        }
    }

    fn seal(&mut self, arrays: &mut [Array<F>], a: usize) {
        if let Some(packed) = &mut self.0 {
            packed.seal(a, &mut arrays[a]);
        }
    }

    fn seal_all(&mut self, arrays: &mut [Array<F>]) {
        for a in 0..arrays.len() {
            self.seal(arrays, a);
        }
    }

    /// The finished packed templates of a sealed build's `arrays`.
    fn finish(mut self, arrays: &mut [Array<F>]) -> Option<PackedTemplates<F>> {
        self.seal_all(arrays);
        if let Some(packed) = &mut self.0 {
            packed.finish(arrays.len());
        }
        self.0
    }
}

/// Test control of the ordinary build entry: on this thread, every circuit
/// built inside [`test_build::packed`] packs its templates midway, exactly
/// as [`UniformCircuit::build_packed_rows_grouped_with_release`] does.
#[cfg(test)]
pub(crate) mod test_build {
    use std::cell::Cell;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    thread_local! {
        static PACK: Cell<bool> = const { Cell::new(false) };
    }
    /// Process-wide (a proof writes its M table on pool threads); 0 for the
    /// crate's own size.
    static M_PLAN_GROUP: AtomicUsize = AtomicUsize::new(0);

    /// Process-wide: whether sealed wirings keep the builder's form.
    static BUILDER_FORM: AtomicBool = AtomicBool::new(false);

    pub(crate) fn set_builder_form(on: bool) {
        BUILDER_FORM.store(on, Ordering::SeqCst);
    }

    pub(crate) fn builder_form() -> bool {
        BUILDER_FORM.load(Ordering::SeqCst)
    }

    pub(super) fn m_plan_group() -> Option<usize> {
        Some(M_PLAN_GROUP.load(Ordering::SeqCst)).filter(|bytes| *bytes != 0)
    }

    /// Proofs made from now on group their M plans by `bytes` (`None`: the
    /// crate's own size).
    pub(crate) fn set_m_plan_group(bytes: Option<usize>) {
        M_PLAN_GROUP.store(bytes.unwrap_or(0), Ordering::SeqCst);
    }

    pub(super) fn pack() -> bool {
        PACK.with(Cell::get)
    }

    /// Runs `build` with this thread's ordinary builds packing midway.
    pub(crate) fn packed<T>(build: impl FnOnce() -> T) -> T {
        struct Reset(bool);
        impl Drop for Reset {
            fn drop(&mut self) {
                PACK.with(|pack| pack.set(self.0));
            }
        }
        let _reset = Reset(PACK.with(|pack| pack.replace(true)));
        build()
    }
}

#[path = "fixed_values.rs"]
mod fixed_values;
#[path = "program_artifact.rs"]
mod program_artifact;
use fixed_values::FixedValues;
#[path = "proving_memory.rs"]
mod proving_memory;
#[path = "public_retention.rs"]
mod public_retention;
pub use proving_memory::PREPARATION_CHECK_ROWS;

/// Wipes an array's private value columns and frees them, the whole pages of
/// each going back to the system at once: a build places its private values
/// while its witness grows, and the allocator would keep the columns' pages
/// into the proof ([`crate::prof::discard_pages`]).
pub(crate) fn release_columns<F: zeroize::Zeroize>(columns: &mut Vec<Vec<F>>) {
    for column in columns.iter_mut() {
        // (Wipes the whole buffer and leaves the column empty, its buffer
        // its own.)
        zeroize::Zeroize::zeroize(column);
        let bytes = column.capacity() * size_of::<F>();
        // SAFETY: the emptied column's own buffer, freed right below.
        unsafe { crate::prof::discard_pages(column.as_mut_ptr().cast(), bytes) };
    }
    columns.clear();
}

/// A lookup-chunk array's values where they already are. A chunk column's
/// slot `(p << rho) | (j << sigma) | r` is slot `(p << sigma) | r` of member
/// `j`'s column in the array the chunk was made from, and zero past the
/// members ([`chunk_arrays`]): a packed build reads them there, through its
/// placement, instead of holding a second copy of every moved column.
struct ChunkView {
    source: usize,
    sigma: usize,
    /// Per chunk column, its members' columns in the source.
    cells: Vec<Vec<usize>>,
}

/// Per array, what stands in for its values ([`ChunkView`]); none past the
/// list's end.
#[derive(Default)]
struct ChunkViews(Vec<Option<ChunkView>>);

impl ChunkViews {
    fn of(&self, a: usize) -> Option<&ChunkView> {
        self.0.get(a).and_then(Option::as_ref)
    }

    /// Array `a`'s value of cell `k` at slot `i`.
    fn value<F: Field>(&self, arrays: &[Array<F>], a: usize, k: usize, i: usize) -> F {
        let Some(view) = self.of(a) else {
            return arrays[a].values[k][i];
        };
        let (rho, sigma) = (arrays[a].rho, view.sigma);
        let (p, r) = (i >> rho, i & ((1 << rho) - 1));
        match view.cells[k].get(r >> sigma) {
            Some(&cell) => {
                arrays[view.source].values[cell][(p << sigma) | (r & ((1 << sigma) - 1))]
            }
            None => F::ZERO,
        }
    }
}

/// A linear combination's value at slot `i` of array `a`, from the arrays'
/// values (multiplicities are counted before the layout exists).
fn eval_lin<F: Field>(
    arrays: &[Array<F>],
    views: &ChunkViews,
    pi: &[usize],
    a: usize,
    lin: &Lin<F>,
    i: usize,
) -> F {
    let rho = arrays[a].rho;
    let (p, r) = (i >> rho, i & ((1 << rho) - 1));
    lin.iter()
        .map(|t| {
            let coef = t.coef[r];
            match &t.src {
                Src::One => coef,
                Src::Own(k) => coef * views.value(arrays, a, *k, i),
                Src::Link { array, cell, map } => match map[r] {
                    Some(rr) => {
                        let pp = if pi[arrays[*array].family] == 0 { 0 } else { p };
                        let at = (pp << arrays[*array].rho) | rr;
                        coef * views.value(arrays, *array, *cell, at)
                    }
                    None => F::ZERO,
                },
                Src::All { .. } => panic!("sum terms appear only in the sum row"),
            }
        })
        .sum()
}

/// Whether r is present under `(sigma, inner, outer)`.
fn field_present(f: (usize, usize, usize), r: usize) -> bool {
    let (sigma, inner, outer) = f;
    (r & ((1 << sigma) - 1)) < inner && (r >> sigma) < outer
}

/// The lookup arrays that read table `tid` (in lookup order) and how many
/// lookups they make into it over their present instances (`instances(a)`
/// for array `a`): public structure. `tuples(a)` gives array `a`'s name and
/// the widths of its tuples into the table. Panics, naming the array, when
/// one of them is not `cells` wide, as it does when a tuple is in no entry.
fn table_readers(
    lookup_arrays: &[(usize, usize, usize)],
    tuples: impl Fn(usize) -> (&'static str, Vec<usize>),
    instances: impl Fn(usize) -> usize,
    tid: u32,
    cells: usize,
    what: &str,
) -> (Vec<usize>, usize) {
    let mut readers = Vec::new();
    let mut lookups = 0;
    for &(a, _, _) in lookup_arrays {
        let (name, arities) = tuples(a);
        if arities.is_empty() {
            continue;
        }
        let n = instances(a);
        if n > 0 && arities.iter().any(|&k| k != cells) {
            panic!("{name}: a {what} tuple is in table {tid}");
        }
        readers.push(a);
        lookups += n * arities.len();
    }
    (readers, lookups)
}

/// Splits each family whose instance count `n` sits just past a power of
/// two (`2^k < n < 1.5 2^k`, `2^k >= 8`) at `2^k`: its arrays keep the
/// instances `p < 2^k`, and clones in a new family take the rest, shifted down
/// by `2^k`. A block of `2^(k+1)` instances that was up to half empty becomes
/// one dense block and one of `next_pow2(n - 2^k)`.
///
/// Links stay within a family (or read a global array), so the clones' links
/// point at the clones; copy sites on the arrays split with them, reads of a
/// split export are renumbered, and a sum over a split array also sums its
/// clone. Returns, per original array, its clone and the slot shift.
fn split_families<F: Scalar>(
    arrays: &mut Vec<Array<F>>,
    sealed: &mut Sealed<F>,
    pi: &mut Vec<usize>,
    counts: &mut Vec<usize>,
    copies: &mut Copies<F>,
    table_specs: &[(usize, u32)],
) -> Vec<Option<(usize, usize)>> {
    let mut split_of: Vec<Option<(usize, usize)>> = vec![None; arrays.len()];
    let mut export_split: HashMap<usize, (usize, usize)> = HashMap::new();
    // These declarations bind an exact array to its table, transcript phase
    // or fill callback. Keep that family intact when splitting would create
    // a second array not named by the declaration.
    let intact: HashSet<usize> = copies
        .challenge
        .cells
        .iter()
        .map(|&(a, _)| a)
        .chain(copies.link.arrays.iter().copied())
        .chain(copies.late_io.iter().map(|&(_, a, _, _)| a))
        .chain(
            copies
                .link
                .binding
                .iter()
                .flat_map(|(cells, _)| cells.iter().map(|&(a, _, _)| a)),
        )
        .chain(copies.wallet.iter().map(|&(a, _)| a))
        .chain(table_specs.iter().map(|&(a, _)| a))
        .map(|a| arrays[a].family)
        .collect();
    for f in 0..pi.len() {
        let n = counts[f];
        if pi[f] == 0 || intact.contains(&f) {
            continue;
        }
        let k = pi[f] - 1;
        if (1usize << k) >= n || (1usize << k) < 8 || 2 * (n - (1usize << k)) >= (1usize << k) {
            continue;
        }
        let r = n - (1usize << k);
        let (f2, pi2) = (pi.len(), r.next_power_of_two().trailing_zeros() as usize);
        pi.push(pi2);
        counts.push(r);
        pi[f] = k;
        counts[f] = 1 << k;
        let members: Vec<usize> = (0..arrays.len())
            .filter(|&a| arrays[a].family == f)
            .collect();
        // (The members' templates are cloned from the builder's form.)
        for &a in &members {
            sealed.unseal(arrays, a);
        }
        let first = arrays.len();
        let clone_of: HashMap<usize, usize> = members
            .iter()
            .enumerate()
            .map(|(i, &a)| (a, first + i))
            .collect();
        let remap = |lin: &Lin<F>| -> Lin<F> {
            lin.iter()
                .map(|t| Term {
                    src: match &t.src {
                        Src::Link { array, cell, map } if clone_of.contains_key(array) => {
                            Src::Link {
                                array: clone_of[array],
                                cell: *cell,
                                map: map.clone(),
                            }
                        }
                        src => src.clone(),
                    },
                    coef: t.coef.clone(),
                })
                .collect()
        };
        for &a in &members {
            let arr = &arrays[a];
            let shift = (1usize << k) << arr.rho;
            let slots2 = (1usize << pi2) << arr.rho;
            let values: Vec<Vec<F>> = arr
                .values
                .iter()
                .map(|col| {
                    (0..slots2)
                        .map(|i| col.get(shift + i).copied().unwrap_or(F::ZERO))
                        .collect()
                })
                .collect();
            let rows = arr
                .rows
                .iter()
                .map(|row| [remap(&row[0]), remap(&row[1]), remap(&row[2])])
                .collect();
            let lookups = arr
                .lookups
                .iter()
                .map(|(t, tuple)| (*t, tuple.iter().map(&remap).collect()))
                .collect();
            let clone = Array {
                name: "split family remainder",
                family: f2,
                rho: arr.rho,
                r_count: arr.r_count,
                fixed: arr.fixed,
                lookups,
                widths: arr.widths.clone(),
                rows,
                values,
            };
            split_of[a] = Some((clone_of[&a], shift));
            arrays.push(clone);
            split_of.push(None);
        }
        for &a in &members {
            let shift = (1usize << k) << arrays[a].rho;
            for col in arrays[a].values.iter_mut() {
                col.truncate(shift);
            }
        }
        // Copy sites on the members split with them.
        let n_ex = copies.exports.len();
        for e in 0..n_ex {
            let a = copies.exports[e].array;
            if let Some(&a2) = clone_of.get(&a) {
                let tuple = copies.exports[e].tuple.iter().map(&remap).collect();
                export_split.insert(e, (copies.exports.len(), (1usize << k) << arrays[a].rho));
                copies.exports.push(Export { array: a2, tuple });
            }
        }
        let n_im = copies.imports.len();
        for m in 0..n_im {
            let b = copies.imports[m].array;
            if let Some(&b2) = clone_of.get(&b) {
                let shift = (1usize << k) << arrays[b].rho;
                let slots2 = (1usize << pi2) << arrays[b].rho;
                let rest: Vec<Option<(usize, usize)>> = (0..slots2)
                    .map(|i| copies.imports[m].from.get(shift + i).copied().flatten())
                    .collect();
                copies.imports[m].from.truncate(shift);
                let tuple = copies.imports[m].tuple.iter().map(&remap).collect();
                if rest.iter().any(|x| x.is_some()) {
                    copies.imports.push(Import {
                        array: b2,
                        tuple,
                        from: rest,
                    });
                }
            }
        }
    }
    // Reads of split exports, renumbered.
    for im in copies.imports.iter_mut() {
        for x in im.from.iter_mut() {
            if let Some((e, i)) = *x
                && let Some(&(e2, shift)) = export_split.get(&e)
                && i >= shift
            {
                *x = Some((e2, i - shift));
            }
        }
    }
    // A sum over a split array sums its clone too.
    let clones: Vec<(usize, usize)> = split_of
        .iter()
        .enumerate()
        .filter_map(|(a, s)| s.map(|(a2, _)| (a, a2)))
        .collect();
    if !clones.is_empty() {
        for a in 0..arrays.len() {
            sealed.unseal(arrays, a);
        }
        for arr in arrays.iter_mut() {
            for row in arr.rows.iter_mut() {
                for lin in row.iter_mut() {
                    let extra: Vec<Term<F>> = lin
                        .iter()
                        .filter_map(|t| match &t.src {
                            Src::All { array, cell } => {
                                clones.iter().find(|(a, _)| a == array).map(|(_, a2)| Term {
                                    src: Src::All {
                                        array: *a2,
                                        cell: *cell,
                                    },
                                    coef: t.coef.clone(),
                                })
                            }
                            _ => None,
                        })
                        .collect();
                    lin.extend(extra);
                }
            }
        }
    }
    split_of
}

/// Moves each array's chunk lookups into chunk arrays. The lookups of an
/// array into one table whose tuples are single cells with unit coefficients
/// form a group; its cells become the cells of one array whose instance
/// `j 2^rho + r` is lookup j at instance r, so the group costs one lookup row
/// (and its cells one block each) instead of one per chunk. References to the
/// moved cells become links shifted to chunk j; a lookup that reads a moved
/// cell through another coefficient (a narrow chunk's shifted range check)
/// stays with its array.
fn chunk_arrays<F: Scalar>(
    arrays: &mut Vec<Array<F>>,
    sealed: &mut Sealed<F>,
    rfield: &mut Vec<(usize, usize, usize)>,
    moved: &mut Vec<Vec<Option<(usize, usize, usize)>>>,
    challenge: &mut ChallengeRows<F>,
) -> ChunkViews {
    let n_user = arrays.len();
    let mut views = ChunkViews::default();
    for a in 0..n_user {
        if arrays[a].fixed || sealed.lookups_len(arrays, a) < 2 {
            continue;
        }
        // Groups by (table, tuple length) in first-seen order; a cell joins at
        // most one group.
        let candidates = sealed.chunk_candidates(arrays, a);
        let mut groups: Vec<((u32, usize), Vec<(usize, Vec<usize>)>)> = Vec::new();
        let mut used: HashSet<usize> = HashSet::new();
        for (li, (tid, cells)) in candidates.iter().enumerate() {
            let Some(cells) = cells.clone() else {
                continue;
            };
            if cells.iter().any(|c| used.contains(c))
                || cells.iter().collect::<HashSet<_>>().len() != cells.len()
            {
                continue;
            }
            used.extend(cells.iter().copied());
            let key = (*tid, cells.len());
            match groups.iter_mut().find(|g| g.0 == key) {
                Some(g) => g.1.push((li, cells)),
                None => groups.push((key, vec![(li, cells)])),
            }
        }
        let mut dropped: Vec<usize> = Vec::new();
        for ((tid, width), members) in groups.into_iter().filter(|g| g.1.len() >= 2) {
            let ca = arrays.len();
            let src = &arrays[a];
            let sigma = src.rho;
            let rho = sigma + members.len().next_power_of_two().trailing_zeros() as usize;
            let p_slots = src.values[0].len() >> sigma;
            // A packed build, whose values are released with the build, has
            // the chunk read its members' columns instead of a copy.
            let mut values = match &sealed.0 {
                Some(_) => vec![Vec::new(); width],
                None => vec![vec![F::ZERO; p_slots << rho]; width],
            };
            for (j, (_, cells)) in members.iter().enumerate() {
                for (k, &c) in cells.iter().enumerate() {
                    if !values[k].is_empty() {
                        for p in 0..p_slots {
                            for r in 0..1usize << sigma {
                                values[k][(p << rho) | (j << sigma) | r] =
                                    src.values[c][(p << sigma) | r];
                            }
                        }
                    }
                    moved[a][c] = Some((ca, k, j));
                }
            }
            if sealed.0.is_some() {
                views.0.resize_with(ca, || None);
                views.0.push(Some(ChunkView {
                    source: a,
                    sigma,
                    cells: (0..width)
                        .map(|k| members.iter().map(|(_, cells)| cells[k]).collect())
                        .collect(),
                }));
            }
            let widths = (0..width)
                .map(|k| {
                    members
                        .iter()
                        .map(|(_, cells)| src.widths[cells[k]])
                        .max()
                        .unwrap()
                })
                .collect();
            let n = 1usize << rho;
            let chunk = Array {
                name: "lookup chunks",
                family: src.family,
                rho,
                r_count: members.len(),
                fixed: false,
                lookups: vec![(tid, (0..width).map(|k| own(k, n)).collect())],
                widths,
                rows: Vec::new(),
                values,
            };
            rfield.push((sigma, src.r_count, members.len()));
            moved.push(vec![None; width]);
            dropped.extend(members.iter().map(|(li, _)| *li));
            arrays.push(chunk);
        }
        // One order-preserving pass. Removing each grouped lookup separately
        // shifted every later lookup once per removal.
        let mut removed = vec![false; candidates.len()];
        for li in dropped {
            removed[li] = true;
        }
        sealed.retain_lookups(arrays, a, &removed);
    }
    // References to moved cells become links into their chunk arrays.
    let rhos: Vec<usize> = arrays.iter().map(|a| a.rho).collect();
    let relink = |a: usize, t: &mut Term<F>| {
        let new = match &t.src {
            Src::Own(k) => moved[a][*k].map(|(ca, kc, j)| {
                let sigma = rhos[a];
                Src::Link {
                    array: ca,
                    cell: kc,
                    map: (0..1usize << sigma)
                        .map(|r| field_present(rfield[a], r).then_some((j << sigma) | r))
                        .collect(),
                }
            }),
            Src::Link { array, cell, map } => moved[*array][*cell].map(|(ca, kc, j)| {
                let sigma = rhos[*array];
                Src::Link {
                    array: ca,
                    cell: kc,
                    map: map.iter().map(|m| m.map(|t| (j << sigma) | t)).collect(),
                }
            }),
            Src::All { array, cell } => {
                assert!(
                    moved[*array][*cell].is_none(),
                    "sum over a moved chunk column"
                );
                None
            }
            Src::One => None,
        };
        if let Some(s) = new {
            t.src = s;
        }
    };
    // (A sealed array's packed terms are relinked as they are.)
    let mut shifted = HashMap::new();
    for a in 0..arrays.len() {
        if let Some(packed) = &mut sealed.0 {
            packed.relink(a, moved, &rhos, rfield, &mut shifted);
        }
        let arr = &mut arrays[a];
        for row in &mut arr.rows {
            for lin in row.iter_mut() {
                for term in lin {
                    relink(a, term);
                }
            }
        }
        for (_, tuple) in &mut arr.lookups {
            for lin in tuple.iter_mut() {
                for term in lin {
                    relink(a, term);
                }
            }
        }
    }
    for (a, row) in &mut challenge.rows {
        for (term, _) in row.iter_mut().flatten() {
            relink(*a, term);
        }
    }
    views
}

/// Moves arrays built from array index 0 and family 0 to array index `at`
/// and family `fam_at`: every link and sum term shifts with them (combining
/// separately built circuits into one).
pub fn relocate<F>(arrays: &mut [Array<F>], at: usize, fam_at: usize) {
    let shift = |lin: &mut Lin<F>| {
        for t in lin.iter_mut() {
            match &mut t.src {
                Src::Link { array, .. } | Src::All { array, .. } => *array += at,
                Src::One | Src::Own(_) => {}
            }
        }
    };
    for arr in arrays.iter_mut() {
        arr.family += fam_at;
        for row in &mut arr.rows {
            for lin in row.iter_mut() {
                shift(lin);
            }
        }
        for (_, tuple) in &mut arr.lookups {
            for lin in tuple.iter_mut() {
                shift(lin);
            }
        }
    }
}

/// Copy-argument layout: export sites (exporting array, entry array, table
/// id, tuple in the entry array's frame), the reads switched off for some r
/// (right-hand side per r), the reads switched off per instance (their mask
/// column: index array, cell), the index column array of each site array,
/// and the entry arrays.
type CopyLayout<F> = (
    Vec<(usize, usize, u32, Vec<Lin<F>>)>,
    HashMap<(usize, usize), Vec<F>>,
    HashMap<(usize, usize), (usize, usize)>,
    Vec<(usize, usize)>,
    Vec<usize>,
);

/// Lays out the copy argument. Every present instance of an export gets an
/// address (from 1). Each site array gets one constant array of index
/// columns, one per site: an export's entry addresses, or the address each
/// read names (0 where a read is off). A read becomes a lookup of
/// (address, values) under table id `COPY_TABLE + 1 + k` for `k` values,
/// with right-hand side 0 where it is off: a per-r coefficient when every
/// present p of an r agrees, else a constant mask column (one more index
/// column, 1 where the instance reads). An export becomes an entry array
/// (multiplicities, counted here, and helpers) whose row the LogUp code
/// writes like a table entry's: `g (alpha - t) = m`.
fn copy_layout<F: Scalar>(
    arrays: &mut Vec<Array<F>>,
    sealed: &Sealed<F>,
    pi: &[usize],
    counts: &[usize],
    rfield: &mut Vec<(usize, usize, usize)>,
    moved: &mut Vec<Vec<Option<(usize, usize, usize)>>>,
    copies: &Copies<F>,
) -> CopyLayout<F> {
    let mut sites = Vec::new();
    let mut mask = HashMap::new();
    let mut mask_col = HashMap::new();
    let mut index_arrays = Vec::new();
    let mut helpers = Vec::new();
    if copies.exports.is_empty() && copies.imports.is_empty() {
        return (sites, mask, mask_col, index_arrays, helpers);
    }
    let slots = |arrays: &[Array<F>], a: usize| 1usize << (pi[arrays[a].family] + arrays[a].rho);
    let present = |arrays: &[Array<F>], rfield: &[(usize, usize, usize)], a: usize, i: usize| {
        let rho = arrays[a].rho;
        (i >> rho) < counts[arrays[a].family] && field_present(rfield[a], i & ((1 << rho) - 1))
    };
    // Copy tuples read cells that stay in place (no range chunks, no sums).
    let in_arrays = ChunkViews::default();
    let in_place = |arrays: &[Array<F>],
                    moved: &[Vec<Option<(usize, usize, usize)>>],
                    a: usize,
                    lin: &Lin<F>| {
        for t in lin {
            let ok = match &t.src {
                Src::One => true,
                Src::Own(k) => moved[a][*k].is_none(),
                Src::Link { array, cell, .. } => moved[*array][*cell].is_none(),
                Src::All { .. } => false,
            };
            assert!(ok, "{}: a copy tuple reads cells in place", arrays[a].name);
        }
    };
    let ident = |n: usize| -> Vec<Option<usize>> { (0..n).map(Some).collect() };
    let addr_term = |x: usize, cell: usize, n: usize| -> Lin<F> {
        vec![Term {
            src: Src::Link {
                array: x,
                cell,
                map: ident(n),
            },
            coef: vec![F::ONE; n].into(),
        }]
    };
    // Addresses of the entries.
    let mut addr: Vec<Vec<u64>> = Vec::new();
    let mut next = 1u64;
    for e in &copies.exports {
        let mut v = vec![0u64; slots(arrays, e.array)];
        for (i, x) in v.iter_mut().enumerate() {
            if present(arrays, rfield, e.array, i) {
                *x = next;
                next += 1;
            }
        }
        addr.push(v);
    }
    let abits = (64 - next.leading_zeros()) as u16;
    // Index columns: per site array, its exports' columns, then its reads'.
    let mut columns: BTreeMap<usize, Vec<Vec<F>>> = BTreeMap::new();
    let mut ex_cell = Vec::new();
    for (e, ex) in copies.exports.iter().enumerate() {
        let col = columns.entry(ex.array).or_default();
        ex_cell.push(col.len());
        col.push(addr[e].iter().map(|x| F::from(*x)).collect());
    }
    let mut im_cell = Vec::new();
    let mut im_mask: Vec<Option<usize>> = Vec::new();
    for im in &copies.imports {
        let a = im.array;
        assert_eq!(
            im.from.len(),
            slots(arrays, a),
            "{}: one source per slot",
            arrays[a].name
        );
        let reads = |i: usize| present(arrays, rfield, a, i) && im.from[i].is_some();
        let col: Vec<F> = im
            .from
            .iter()
            .enumerate()
            .map(|(i, f)| match f {
                Some((e, j)) if present(arrays, rfield, a, i) => F::from(addr[*e][*j]),
                _ => F::ZERO,
            })
            .collect();
        // Off per instance when the present p of some r disagree.
        let (rho, fam) = (arrays[a].rho, arrays[a].family);
        let per_r = (0..1usize << rho).all(|r| {
            let on: Vec<bool> = (0..counts[fam])
                .map(|p| (p << rho) | r)
                .filter(|i| present(arrays, rfield, a, *i))
                .map(reads)
                .collect();
            on.iter()
                .all(|b| *b == on.first().copied().unwrap_or(false))
        });
        let mcol: Option<Vec<F>> = (!per_r).then(|| {
            (0..im.from.len())
                .map(|i| if reads(i) { F::ONE } else { F::ZERO })
                .collect()
        });
        let cols = columns.entry(a).or_default();
        im_cell.push(cols.len());
        cols.push(col);
        im_mask.push(mcol.map(|m| {
            cols.push(m);
            cols.len() - 1
        }));
    }
    let mut idx_of: HashMap<usize, usize> = HashMap::new();
    for (a, cols) in columns {
        let x = arrays.len();
        let (family, rho, r_count) = (arrays[a].family, arrays[a].rho, arrays[a].r_count);
        let k = cols.len();
        arrays.push(Array {
            name: "copy index",
            family,
            rho,
            r_count,
            fixed: true,
            lookups: Vec::new(),
            widths: vec![abits; k],
            rows: Vec::new(),
            values: cols,
        });
        let f = rfield[a];
        rfield.push(f);
        moved.push(vec![None; k]);
        idx_of.insert(a, x);
        index_arrays.push((a, x));
    }
    // Reads: lookups of (address, values), and the entries' multiplicities.
    let mut mult: Vec<Vec<u64>> = copies
        .exports
        .iter()
        .map(|e| vec![0u64; slots(arrays, e.array)])
        .collect();
    for (s, im) in copies.imports.iter().enumerate() {
        let a = im.array;
        for lin in &im.tuple {
            in_place(arrays, moved, a, lin);
        }
        let (rho, fam) = (arrays[a].rho, arrays[a].family);
        let n = 1usize << rho;
        let mut on = vec![F::ZERO; n];
        let mut off = false;
        if im_mask[s].is_none() {
            for (r, o) in on.iter_mut().enumerate() {
                let reads: Vec<bool> = (0..counts[fam])
                    .map(|p| (p << rho) | r)
                    .filter(|i| present(arrays, rfield, a, *i))
                    .map(|i| im.from[i].is_some())
                    .collect();
                if reads.is_empty() {
                    continue;
                }
                if reads[0] {
                    *o = F::ONE;
                } else {
                    off = true;
                }
            }
        }
        for i in (0..slots(arrays, a)).filter(|i| present(arrays, rfield, a, *i)) {
            let Some((e, j)) = im.from[i] else { continue };
            let ex = &copies.exports[e];
            assert!(
                present(arrays, rfield, ex.array, j),
                "{}: a read names a present entry",
                arrays[a].name
            );
            assert_eq!(
                im.tuple.len(),
                ex.tuple.len(),
                "{}: copy tuples of one width",
                arrays[a].name
            );
            for (k, (li, le)) in im.tuple.iter().zip(&ex.tuple).enumerate() {
                assert!(
                    eval_lin(arrays, &in_arrays, pi, a, li, i)
                        == eval_lin(arrays, &in_arrays, pi, ex.array, le, j),
                    "{} slot {i}: copied value {k} equals {} slot {j}'s",
                    arrays[a].name,
                    arrays[ex.array].name
                );
            }
            // Public: the entry a read names is the program's source map (its
            // address sits in a constant index column), never a value.
            mult[e][j] += 1;
        }
        let mut tuple = vec![addr_term(idx_of[&a], im_cell[s], n)];
        tuple.extend(im.tuple.iter().cloned());
        let li = sealed.lookups_len(arrays, a);
        arrays[a]
            .lookups
            .push((COPY_TABLE + tuple.len() as u32, tuple));
        if let Some(k) = im_mask[s] {
            mask_col.insert((a, li), (idx_of[&a], k));
        } else if off {
            mask.insert((a, li), on);
        }
    }
    // Entries: per export, an array of multiplicities and helpers that reads
    // the exported values in place.
    for (e, ex) in copies.exports.iter().enumerate() {
        let a = ex.array;
        for lin in &ex.tuple {
            in_place(arrays, moved, a, lin);
        }
        let (family, rho, r_count) = (arrays[a].family, arrays[a].rho, arrays[a].r_count);
        let n = 1usize << rho;
        let reframe = |lin: &Lin<F>| -> Lin<F> {
            lin.iter()
                .map(|t| Term {
                    src: match &t.src {
                        Src::Own(k) => Src::Link {
                            array: a,
                            cell: *k,
                            map: ident(n),
                        },
                        s => s.clone(),
                    },
                    coef: t.coef.clone(),
                })
                .collect()
        };
        let mut tuple = vec![addr_term(idx_of[&a], ex_cell[e], n)];
        tuple.extend(ex.tuple.iter().map(reframe));
        let mbits = (64 - mult[e].iter().max().copied().unwrap_or(0).leading_zeros()).max(1) as u16;
        let wa = arrays.len();
        let total = slots(arrays, a);
        arrays.push(Array {
            name: "copy entries",
            family,
            rho,
            r_count,
            fixed: false,
            lookups: Vec::new(),
            widths: vec![mbits, 255],
            rows: vec![[Vec::new(), Vec::new(), Vec::new()]],
            values: vec![
                mult[e].iter().map(|m| F::from(*m)).collect(),
                crate::kern::zeroed(total),
            ],
        });
        let f = rfield[a];
        rfield.push(f);
        moved.push(vec![None; 2]);
        sites.push((a, wa, COPY_TABLE + tuple.len() as u32, tuple));
        helpers.push(wa);
    }
    (sites, mask, mask_col, index_arrays, helpers)
}

/// Place equal-sized constraint blocks in stable array order. All blocks of
/// one array have the same occupied offsets. Once a base collides it can
/// never become available again, and a nonempty block occupies its own base
/// for every subsequent copy. Only a change of array restarts the search.
fn place_constraints(
    bits: &[usize],
    counts: &[usize],
    present: &[Vec<usize>],
) -> (Vec<Vec<usize>>, usize) {
    let mut order: Vec<_> = (0..counts.len()).filter(|&a| counts[a] != 0).collect();
    order.sort_by_key(|&a| std::cmp::Reverse(bits[a]));
    let mut bases = vec![Vec::new(); counts.len()];
    let mut used = Vec::<u64>::new();
    let mut first_free = 0usize;
    let mut extent = 1;
    for a in order {
        let size = 1usize << bits[a];
        let mut base = first_free / size * size;
        let rows = &present[a];
        let Some(&last) = rows.last() else {
            bases[a] = vec![base; counts[a]];
            extent = extent.max(base);
            continue;
        };
        bases[a].reserve_exact(counts[a]);
        for _ in 0..counts[a] {
            while rows.iter().any(|i| {
                let x = base + i;
                used.get(x >> 6)
                    .is_some_and(|word| word & (1 << (x & 63)) != 0)
            }) {
                base += size;
            }
            extent = extent.max(base + last + 1);
            used.resize(extent.div_ceil(64), 0);
            for i in rows {
                let x = base + i;
                used[x >> 6] |= 1 << (x & 63);
            }
            bases[a].push(base);
            base += size;
        }
        // All lower bits of the current word are already occupied.
        while let Some(word) = used.get(first_free >> 6) {
            let occupied = word.trailing_ones() as usize;
            first_free = (first_free & !63) + occupied;
            if occupied < 64 {
                break;
            }
        }
    }
    (bases, extent)
}

/// Witness rows being filled: taken stripes per row, each row's class (0
/// while unused) and widest cell.
#[derive(Clone, Default)]
struct Rows {
    occ: Vec<u128>,
    class: Vec<u8>,
    bounds: Vec<usize>,
}

/// Where a block's present instances land in its window, per stripe-width
/// choice `g`: the window rows holding any, each with the stripes they reach
/// (bit `s` for stripe `s` of the block's `2^g`).
type Claim = Vec<(usize, u128)>;

/// The claims of an array of `2^m` instances on stripes of `2^c` columns,
/// for every `g` up to `max_g` (its instance's low `c + g` bits are columns).
fn claims(present: &[usize], m: usize, c: usize, max_g: usize) -> Vec<Claim> {
    if m < c {
        return Vec::new();
    }
    // Instances arrive in ascending order. At width one, each distinct
    // stripe occupies its own row. Doubling the width joins adjacent rows:
    // the odd child's bits become the high half of the parent mask.
    let mut stripes = Claim::new();
    for &i in present {
        let row = i >> c;
        if stripes.last().is_none_or(|&(last, _)| last != row) {
            stripes.push((row, 1));
        }
    }
    let mut levels = vec![stripes];
    for g in 0..(m - c).min(max_g) {
        let mut parents = Claim::new();
        for &(row, mask) in &levels[g] {
            let parent = row >> 1;
            let bits = mask << ((row & 1) << g);
            if let Some((last, occupied)) = parents.last_mut()
                && *last == parent
            {
                *occupied |= bits;
            } else {
                parents.push((parent, bits));
            }
        }
        levels.push(parents);
    }
    levels
}

/// Places blocks of `2^m` cells on stripes of `2^c` columns, at rows from
/// `min_row` on, largest first. A block of `2^m >= 2^c` cells takes `2^g`
/// aligned stripes by `2^(m - c - g)` aligned rows (its instance's low `c + g`
/// bits are columns, the rest rows); smaller blocks share stripe rows of
/// their class. A block claims only the stripes of its window that hold a
/// present instance (`claims`): its stripes of absent instances, whole rows
/// or the tail of its last row, take other blocks.
/// A row holds one class (`class` from 1: rows commit at their widest cell).
/// Among the placements whose claimed rows end by `limits.0` and whose
/// windows end by `limits.1`, minimize the occupied end, then the window
/// end. Every width represents the same set of occupied stripes, so the
/// number of unused cells within them cannot break a tie.
#[allow(clippy::too_many_arguments)]
fn place(
    sizes: &[(usize, usize, usize, u16, u8)],
    claims: &[Vec<Claim>],
    min_row: usize,
    limits: (usize, usize),
    cols_bits: usize,
    active: usize,
    c: usize,
    rows: &mut Rows,
    blocks_out: &mut [Vec<Block>],
) -> Option<(usize, usize)> {
    let stripes = active >> c;
    assert!((1..=128).contains(&stripes), "1 to 128 stripes");
    let cols = 1usize << cols_bits;
    let free = |rows: &Rows, row: usize, mask: u128, class: u8| {
        rows.occ.get(row).is_none_or(|m| m & mask == 0)
            && rows.class.get(row).is_none_or(|t| *t == 0 || *t == class)
    };
    let take = |rows: &mut Rows, row: usize, mask: u128, width: u16, class: u8| {
        if rows.occ.len() <= row {
            rows.occ.resize(row + 1, 0);
            rows.class.resize(row + 1, 0);
            rows.bounds.resize(row + 1, 1);
        }
        rows.occ[row] |= mask;
        rows.class[row] = class;
        rows.bounds[row] = rows.bounds[row].max(width as usize);
    };
    let (mut end, mut extent) = (min_row, min_row);
    let mut slots: std::collections::HashMap<u8, (usize, usize, usize)> =
        std::collections::HashMap::new();
    for &(a, k, m, width, class) in sizes {
        let block = if m >= c {
            // Key, then g, s0, start, height.
            let mut best: Option<((usize, usize), usize, usize, usize, usize)> = None;
            for (g, claim) in claims[a].iter().enumerate() {
                let w = 1usize << g;
                if w > stripes {
                    break;
                }
                let h = 1usize << (m - c - g);
                let last = claim.last().map_or(0, |(r, _)| r + 1);
                for s0 in (0..stripes).step_by(w).filter(|s0| s0 + w <= stripes) {
                    let mut start = min_row.div_ceil(h) * h;
                    while start + last <= limits.0
                        && start + h <= limits.1
                        && !claim
                            .iter()
                            .all(|&(r, s)| free(rows, start + r, s << s0, class))
                    {
                        start += h;
                    }
                    if start + last > limits.0 || start + h > limits.1 {
                        continue;
                    }
                    let key = (start + last, start + h);
                    if best.is_none_or(|bst| key < bst.0) {
                        best = Some((key, g, s0, start, h));
                    }
                }
            }
            let (_, g, s0, start, h) = best?;
            let claim = &claims[a][g];
            for &(r, s) in claim {
                take(rows, start + r, s << s0, width, class);
            }
            end = end.max(start + claim.last().map_or(0, |(r, _)| r + 1));
            extent = extent.max(start + h);
            Block {
                base: start * cols + (s0 << c),
                lo: c + g,
                hi: cols_bits,
            }
        } else {
            let size = 1usize << m;
            let (row, s, offset) = match slots.get(&class) {
                Some(&(row, s, offset)) if offset + size <= 1 << c => (row, s, offset),
                _ => {
                    let mut row = min_row;
                    let s = loop {
                        if row >= limits.0 {
                            return None;
                        }
                        if let Some(s) = (0..stripes).find(|s| free(rows, row, 1u128 << s, class)) {
                            break s;
                        }
                        row += 1;
                    };
                    (row, s, 0)
                }
            };
            take(rows, row, 1u128 << s, width, class);
            slots.insert(class, (row, s, offset + size));
            end = end.max(row + 1);
            extent = extent.max(row + 1);
            Block {
                base: row * cols + (s << c) + offset,
                lo: m,
                hi: cols_bits,
            }
        };
        blocks_out[a][k] = block;
    }
    Some((end, extent))
}

impl<F: Scalar> UniformCircuit<F> {
    /// Erase retained construction values after the last prover use. Public
    /// program constants remain available for exact program authentication.
    pub fn zeroize_witness_values(&mut self)
    where
        F: zeroize::Zeroize,
    {
        for array in &mut self.arrays {
            if !array.fixed {
                for values in &mut array.values {
                    zeroize::Zeroize::zeroize(values);
                }
            }
        }
    }
    /// Erase and free the private construction values once the witness is
    /// built: the prover reads only the witness, so a circuit about to be
    /// proved need not hold its arrays' values (about as much again as the
    /// witness's nonzero cells). Fixed values stay (the public program's).
    pub fn release_private_values(&mut self)
    where
        F: zeroize::Zeroize,
    {
        self.zeroize_witness_values();
        for array in &mut self.arrays {
            if !array.fixed {
                array.values = Vec::new();
            }
        }
    }
    fn m(&self, a: usize) -> usize {
        self.pi[self.arrays[a].family] + self.arrays[a].rho
    }

    /// The witness index of cell `k` of instance `i` of array `a` (a moved
    /// chunk cell sits in its chunk array).
    pub fn cell_index(&self, a: usize, k: usize, i: usize) -> usize {
        if let Some(Some((a2, shift))) = self.split_of.get(a)
            && i >= *shift
        {
            return self.cell_index(*a2, k, i - shift);
        }
        match self.moved[a][k] {
            Some((ca, kc, j)) => {
                let rho = self.arrays[a].rho;
                let (p, r) = (i >> rho, i & ((1 << rho) - 1));
                self.blocks[ca][kc].index((p << self.arrays[ca].rho) | (j << rho) | r)
            }
            None => self.blocks[a][k].index(i),
        }
    }

    /// Whether r of array `a` is an instance (for every present p).
    fn r_present(&self, a: usize, r: usize) -> bool {
        field_present(self.rfield[a], r)
    }

    /// Present instances of array `a`.
    pub fn instances(&self, a: usize) -> usize {
        self.counts[self.arrays[a].family]
            * (0..1usize << self.arrays[a].rho)
                .filter(|r| self.r_present(a, *r))
                .count()
    }

    /// Cells of array `a` in the witness (moved chunk cells excluded).
    pub fn placed_cells(&self, a: usize) -> usize {
        if self.is_io(a) {
            return 0;
        }
        self.moved[a].iter().filter(|m| m.is_none()).count()
    }

    /// The matrices' degrees in the LogUp challenges: 1 in alpha if any row
    /// carries `alpha - t`, and the highest power of beta.
    pub fn challenge_degrees(&self) -> (usize, usize) {
        if let Some((_, degrees)) = self.verifier_only {
            return degrees;
        }
        let (mut da, mut db) = (0, 0);
        for (a, rows) in self.symbolic().iter().enumerate() {
            for j in 0..rows.len() {
                for mat in 0..3 {
                    for (_, f) in self.sym_lin(a, j, mat) {
                        match f {
                            Factor::One => {}
                            Factor::AlphaMinus(_) => da = 1,
                            Factor::NegBeta(e) => db = db.max(e),
                        }
                    }
                }
            }
        }
        (da, db)
    }

    /// Whether array `a` sits in z's public half.
    pub fn is_io(&self, a: usize) -> bool {
        self.io_arrays.iter().any(|(x, _)| *x == a)
    }

    /// The constraint row of template row `j` of instance `i` of array `a`.
    #[cfg(test)]
    pub fn row_index(&self, a: usize, j: usize, i: usize) -> usize {
        self.row_base[a][j] + i
    }

    /// A global array: its family has no p range (any family may link to it).
    fn global(&self, a: usize) -> bool {
        self.pi[self.arrays[a].family] == 0
    }

    /// Whether slot `i` of array `a` is an instance (`p < count`, r present).
    fn present(&self, a: usize, i: usize) -> bool {
        let arr = &self.arrays[a];
        (i >> arr.rho) < self.counts[arr.family] && self.r_present(a, i & ((1 << arr.rho) - 1))
    }

    /// Lays out the arrays for rows of `2^col_bits` columns and builds the
    /// instance and witness.
    #[allow(clippy::too_many_arguments)]
    pub fn build(
        label: &'static str,
        arrays: Vec<Array<F>>,
        pi: Vec<usize>,
        counts: Vec<usize>,
        table_specs: Vec<(usize, u32)>,
        col_bits: usize,
        io_len: usize,
        seed: &[u8],
    ) -> (Self, Instance<F>, Witness<F>) {
        Self::build_with_copies(
            label,
            arrays,
            pi,
            counts,
            table_specs,
            Copies::default(),
            col_bits,
            io_len,
            seed,
        )
    }

    /// [`Self::build`] with a copy argument: values flow between arrays of
    /// any families through the copy table (LogUp over address and values).
    #[allow(clippy::too_many_arguments)]
    pub fn build_with_copies(
        label: &'static str,
        arrays: Vec<Array<F>>,
        pi: Vec<usize>,
        counts: Vec<usize>,
        table_specs: Vec<(usize, u32)>,
        copies: Copies<F>,
        col_bits: usize,
        io_len: usize,
        seed: &[u8],
    ) -> (Self, Instance<F>, Witness<F>) {
        Self::build_with_copies_at(
            label,
            arrays,
            pi,
            counts,
            table_specs,
            copies,
            col_bits,
            io_len,
            seed,
            None,
        )
    }

    /// [`Self::build_with_copies`] at another circuit's layout (`target`):
    /// its constraint variables, rows and first-phase rows, the extra rows
    /// left empty (each an empty row's blinding term in the proof), and its
    /// fixed rows, which must match as they are (an all-zero fixed row would
    /// commit to the identity, which no verifier takes as an input). Panics
    /// when the circuit does not fit the target.
    #[allow(clippy::too_many_arguments)]
    pub fn build_with_copies_at(
        label: &'static str,
        arrays: Vec<Array<F>>,
        pi: Vec<usize>,
        counts: Vec<usize>,
        table_specs: Vec<(usize, u32)>,
        copies: Copies<F>,
        col_bits: usize,
        io_len: usize,
        seed: &[u8],
        target: Option<Layout>,
    ) -> (Self, Instance<F>, Witness<F>) {
        let (c, i, w, _) = Self::build_rows(
            label,
            arrays,
            pi,
            counts,
            table_specs,
            copies,
            col_bits,
            io_len,
            seed,
            target,
        );
        (c, i, w)
    }

    /// [`Self::build_with_copies_at`], and what the build wrote in each row
    /// of the witness ([`RowFill`]): rows holding declared cells, rows the layout
    /// leaves empty, and padding fixed rows (a 1 in column 0). Exact for this
    /// witness as built: a caller that proves it unchanged may give the
    /// prover these rows, which it then never reads (their pages are never
    /// allocated); any changed witness must be proved without them.
    #[allow(clippy::too_many_arguments)]
    pub fn build_rows(
        label: &'static str,
        arrays: Vec<Array<F>>,
        pi: Vec<usize>,
        counts: Vec<usize>,
        table_specs: Vec<(usize, u32)>,
        copies: Copies<F>,
        col_bits: usize,
        io_len: usize,
        seed: &[u8],
        target: Option<Layout>,
    ) -> (Self, Instance<F>, Witness<F>, Vec<RowFill>) {
        Self::build_rows_with_release(
            label,
            arrays,
            pi,
            counts,
            table_specs,
            copies,
            col_bits,
            io_len,
            seed,
            target,
            |_| {},
        )
    }

    /// Native proving can erase each nonpublic array as soon as its values
    /// have been placed in the witness. Public IO and fixed rows are still
    /// available to the subsequent reconstruction and authentication steps.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn build_rows_with_release(
        label: &'static str,
        arrays: Vec<Array<F>>,
        pi: Vec<usize>,
        counts: Vec<usize>,
        table_specs: Vec<(usize, u32)>,
        copies: Copies<F>,
        col_bits: usize,
        io_len: usize,
        seed: &[u8],
        target: Option<Layout>,
        release: impl Fn(&mut Vec<Vec<F>>),
    ) -> (Self, Instance<F>, Witness<F>, Vec<RowFill>) {
        Self::build_rows_grouped_with_release::<3>(
            label,
            arrays,
            pi,
            counts,
            table_specs,
            copies,
            col_bits,
            io_len,
            seed,
            target,
            release,
        )
    }

    /// Independently selected offline grouping for the five-kind engineering compiler.
    /// Production callers continue to use the group-three constructor above.
    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn build_group_four_with_copies_at(
        label: &'static str,
        arrays: Vec<Array<F>>,
        pi: Vec<usize>,
        counts: Vec<usize>,
        table_specs: Vec<(usize, u32)>,
        copies: Copies<F>,
        col_bits: usize,
        io_len: usize,
        seed: &[u8],
        target: Option<Layout>,
    ) -> (Self, Instance<F>, Witness<F>) {
        let (c, i, w, _) = Self::build_rows_grouped_with_release::<4>(
            label,
            arrays,
            pi,
            counts,
            table_specs,
            copies,
            col_bits,
            io_len,
            seed,
            target,
            |_| {},
        );
        (c, i, w)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn build_rows_grouped_with_release<const GROUP: usize>(
        label: &'static str,
        arrays: Vec<Array<F>>,
        pi: Vec<usize>,
        counts: Vec<usize>,
        table_specs: Vec<(usize, u32)>,
        copies: Copies<F>,
        col_bits: usize,
        io_len: usize,
        seed: &[u8],
        target: Option<Layout>,
        release: impl Fn(&mut Vec<Vec<F>>),
    ) -> (Self, Instance<F>, Witness<F>, Vec<RowFill>) {
        let (c, i, witness, rows) = Self::build_rows_grouped::<GROUP>(
            label,
            arrays,
            pi,
            counts,
            table_specs,
            copies,
            col_bits,
            io_len,
            seed,
            target,
            release,
            None,
            None,
        );
        (c, i, witness.expect("dense witness requested"), rows)
    }

    /// [`Self::build_rows_grouped_with_release`] for a circuit that is only
    /// proved and checked against its program (a native operation's): its
    /// templates are packed ([`packed_templates`]) and stay packed. A sealed
    /// wiring hands them over packed already (`templates`, with `arrays`
    /// holding only what was added since); whatever `arrays` still hold in
    /// the builder's form is packed first. The build's stages rewrite them
    /// an array at a time. The circuit is the same.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn build_packed_rows_grouped_with_release<const GROUP: usize>(
        label: &'static str,
        arrays: Vec<Array<F>>,
        templates: PackedTemplates<F>,
        pi: Vec<usize>,
        counts: Vec<usize>,
        table_specs: Vec<(usize, u32)>,
        copies: Copies<F>,
        col_bits: usize,
        io_len: usize,
        seed: &[u8],
        target: Option<Layout>,
        release: impl Fn(&mut Vec<Vec<F>>),
    ) -> (Self, Instance<F>, Witness<F>, Vec<RowFill>) {
        let (c, i, witness, rows) = Self::build_rows_grouped::<GROUP>(
            label,
            arrays,
            pi,
            counts,
            table_specs,
            copies,
            col_bits,
            io_len,
            seed,
            target,
            release,
            Some(templates),
            None,
        );
        (c, i, witness.expect("dense witness requested"), rows)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn build_rows_grouped<const GROUP: usize>(
        label: &'static str,
        mut arrays: Vec<Array<F>>,
        mut pi: Vec<usize>,
        mut counts: Vec<usize>,
        table_specs: Vec<(usize, u32)>,
        copies: Copies<F>,
        col_bits: usize,
        io_len: usize,
        seed: &[u8],
        target: Option<Layout>,
        release: impl Fn(&mut Vec<Vec<F>>),
        sealed: Option<PackedTemplates<F>>,
        mut indexed: Option<&mut dyn crate::r1cs::IndexedPlacement<F>>,
    ) -> (Self, Instance<F>, Option<Witness<F>>, Vec<RowFill>) {
        // Exercise the same packed template path for any fixture built inside
        // the test scope, including fixtures that request indexed placement.
        #[cfg(test)]
        let sealed = sealed.or_else(|| test_build::pack().then(PackedTemplates::default));
        // A sealed build holds its arrays' templates packed from here on.
        let pack = sealed.is_some();
        let mut sealed = Sealed(sealed);
        sealed.seal_all(&mut arrays);
        // Measurement: the allocator's live bytes at each build stage.
        let heap_marks = crate::prof::memory_enabled()
            .then(|| std::cell::RefCell::new(vec![("start", crate::prof::heap_in_use())]));
        let heap_mark = |name: &'static str| {
            if let Some(m) = &heap_marks {
                m.borrow_mut().push((name, crate::prof::heap_in_use()));
            }
        };
        for (f, (&pf, &cf)) in pi.iter().zip(&counts).enumerate() {
            assert!(cf <= 1 << pf, "family {f}: count fits 2^pi");
        }
        logup_phases::check_with(
            &arrays,
            &|a| sealed.lookups_of(&arrays, a),
            &table_specs,
            &copies,
        );
        let mut copies = copies;
        if copies.product_masks.is_empty() {
            // Every uniform circuit needs private masking even when it has no
            // transcript pool. These gates are real rows of its relation.
            let family = pi.len();
            pi.push(1);
            counts.push(2);
            let array = arrays.len();
            arrays.push(Array {
                name: "independent opening masks",
                family,
                rho: 0,
                r_count: 1,
                fixed: false,
                lookups: vec![],
                widths: vec![255; 3],
                rows: vec![[own(0, 1), own(1, 1), own(2, 1)]],
                values: vec![vec![F::ZERO; 2]; 3],
            });
            copies.product_masks.push((array, [0, 1, 2]));
        }
        let mut product_masks = Vec::new();
        for &(a, cells) in &copies.product_masks {
            let mask = &arrays[a];
            assert!(
                !mask.fixed && sealed.lookups_len(&arrays, a) == 0 && mask.cells() == 3,
                "private masking is an independent three-cell product array"
            );
            assert_eq!(cells, [0, 1, 2]);
            let rows = sealed.rows_of(&arrays, a);
            assert_eq!(rows.len(), 1);
            let n = 1usize << mask.rho;
            for k in 0..3 {
                assert_eq!(mask.widths[k], 255);
                let lin = &rows[0][k];
                assert!(
                    lin.len() == 1
                        && lin[0].src == Src::Own(k)
                        && lin[0].coef[..] == vec![F::ONE; n],
                    "exact private product gate"
                );
            }
            assert!(!copies.io_arrays.iter().any(|(io, _)| *io == a));
            assert!(!copies.exports.iter().any(|e| e.array == a));
            assert!(!copies.imports.iter().any(|e| e.array == a));
            for p in 0..counts[mask.family] {
                for r in 0..mask.r_count {
                    product_masks.push((a, cells, (p << mask.rho) + r));
                }
            }
        }
        // No other array's row reads a mask (one pass for every mask).
        let masks: HashSet<usize> = copies.product_masks.iter().map(|(a, _)| *a).collect();
        for reader in 0..arrays.len() {
            assert!(
                !sealed.rows_read(&arrays, reader, &|array| masks.contains(&array)),
                "a private product mask is not an application input"
            );
        }
        let unique_masks: HashSet<_> = product_masks.iter().copied().collect();
        assert_eq!(
            unique_masks.len(),
            product_masks.len(),
            "distinct private product mask cells"
        );
        assert!(
            product_masks.len() >= 2,
            "two independent private product masks"
        );
        let split_of = split_families(
            &mut arrays,
            &mut sealed,
            &mut pi,
            &mut counts,
            &mut copies,
            &table_specs,
        );
        sealed.seal_all(&mut arrays);
        let mut challenge = std::mem::take(&mut copies.challenge);
        let mut io_arrays = std::mem::take(&mut copies.io_arrays);
        let late_io = std::mem::take(&mut copies.late_io);
        let wallet = copies.wallet.take();
        let wallet_rows = usize::from(wallet.is_some());
        let link = std::mem::take(&mut copies.link);
        // The link's io arrays are io arrays whose values come from rho.
        io_arrays.extend(link.io.iter().copied());
        let link_slots: HashSet<usize> = link.io.iter().map(|x| x.1).collect();
        let is_io: Vec<bool> = (0..arrays.len())
            .map(|a| io_arrays.iter().any(|(x, _)| *x == a))
            .collect();
        // Link-phase arrays (with their split families' clones).
        let mut link_array: Vec<bool> = vec![false; arrays.len()];
        for &a in &link.arrays {
            link_array[a] = true;
            if let Some(Some((c, _))) = split_of.get(a) {
                link_array[*c] = true;
            }
        }
        for &(a, off) in &io_arrays {
            let arr = &arrays[a];
            assert!(
                arr.cells() == 1
                    && sealed.lookups_len(&arrays, a) == 0
                    && sealed.rows_len(&arrays, a) == 0
                    && !arr.fixed,
                "{}: a one-cell io array",
                arr.name
            );
            assert!(
                pi[arr.family] == 0 && counts[arr.family] == 1,
                "{}: an io array is global",
                arr.name
            );
            assert_eq!(
                off % (1usize << arr.rho),
                0,
                "{}: io offset aligned",
                arr.name
            );
        }
        let mut rfield: Vec<(usize, usize, usize)> =
            arrays.iter().map(|a| (a.rho, a.r_count, 1)).collect();
        let mut moved: Vec<Vec<Option<(usize, usize, usize)>>> =
            arrays.iter().map(|a| vec![None; a.cells()]).collect();
        let before_chunks = arrays.len();
        let views = chunk_arrays(
            &mut arrays,
            &mut sealed,
            &mut rfield,
            &mut moved,
            &mut challenge,
        );
        // A link array's chunks move into chunk arrays of the link phase.
        link_array.resize(arrays.len(), false);
        for a in 0..before_chunks {
            if link_array[a] {
                for &(ca, _, _) in moved[a].iter().flatten() {
                    link_array[ca] = true;
                }
            }
        }
        heap_mark("chunks");
        // The copy argument: index columns, reads as lookups, entry arrays.
        let (exports, lookup_mask, lookup_mask_col, index_arrays, mut export_helpers) = copy_layout(
            &mut arrays,
            &sealed,
            &pi,
            &counts,
            &mut rfield,
            &mut moved,
            &copies,
        );
        // LogUp: helper cells and placeholder rows per lookup, a multiplicity
        // and helper array per table, and one sum row.
        let n_user = arrays.len();
        // The columns a packed build creates without a buffer: its lookup
        // chunks' (read from their sources) and the LogUp and table helpers'.
        // No other column may be empty below.
        let mut unbuffered: HashSet<(usize, usize)> = (0..n_user)
            .filter(|&a| views.of(a).is_some())
            .flat_map(|a| (0..arrays[a].cells()).map(move |k| (a, k)))
            .collect();
        let mut phase2: Vec<Vec<bool>> =
            arrays.iter().map(|arr| vec![false; arr.cells()]).collect();
        for &wa in &export_helpers {
            phase2[wa][1] = true;
        }
        let mut lookup_arrays = Vec::new();
        for a in 0..n_user {
            let lk = sealed.lookups_len(&arrays, a);
            if lk == 0 {
                continue;
            }
            let slots = 1usize << (pi[arrays[a].family] + arrays[a].rho);
            let (first_cell, first_row) = (arrays[a].cells(), sealed.rows_len(&arrays, a));
            for _ in 0..lk {
                arrays[a].widths.push(255);
                // A helper column is a zero placeholder that the placement
                // below never copies (the prover fills it after the
                // challenges). A packed build, whose values are released
                // with the build, holds no buffer for it.
                let helper = if pack {
                    unbuffered.insert((a, arrays[a].values.len()));
                    Vec::new()
                } else {
                    crate::kern::zeroed(slots)
                };
                arrays[a].values.push(helper);
                arrays[a].rows.push([Vec::new(), Vec::new(), Vec::new()]);
                phase2[a].push(true);
                moved[a].push(None);
            }
            lookup_arrays.push((a, first_cell, first_row));
        }
        // Builder rows over the challenges: a placeholder row each (the
        // symbolic rows write them), and their cells in the second phase.
        let mut ch_rows: Vec<(usize, usize, [Vec<(Term<F>, Factor)>; 3])> = Vec::new();
        for (a, row) in challenge.rows {
            ch_rows.push((a, sealed.rows_len(&arrays, a), row));
            arrays[a].rows.push([Vec::new(), Vec::new(), Vec::new()]);
        }
        for &(a, k) in &challenge.cells {
            phase2[a][k] = true;
        }
        // Helpers of lookups into a fixed table take few distinct values (one
        // per table entry), so their rows can be committed by value; copy
        // reads' helpers, entries' helpers and the tables' own helpers cannot.
        let mut by_value: Vec<Vec<bool>> =
            arrays.iter().map(|arr| vec![false; arr.cells()]).collect();
        for &(a, first_cell, _) in &lookup_arrays {
            for (j, (tid, _)) in sealed.lookups_of(&arrays, a).iter().enumerate() {
                by_value[a][first_cell + j] = *tid < COPY_TABLE;
            }
        }
        let mut tables = Vec::new();
        for &(va, tid) in &table_specs {
            let (fam, rho, r_count) = (arrays[va].family, arrays[va].rho, arrays[va].r_count);
            let slots = 1usize << (pi[fam] + rho);
            let fva = rfield[va];
            let present =
                |i: usize| (i >> rho) < counts[fam] && field_present(fva, i & ((1 << rho) - 1));
            // Count every lookup into this table obliviously: looked-up tuples
            // and a witness table's entries are private, so no memory access or
            // branch follows their values (`oblivious_histogram`). The entries'
            // slots, the readers' instances and a fixed table's values are
            // public structure.
            let entries: Vec<usize> = (0..slots).filter(|i| present(*i)).collect();
            let (cells, fixed) = (arrays[va].cells(), arrays[va].fixed);
            let table = oblivious_histogram::Table::gather(cells, &entries, fixed, |k, i| {
                arrays[va].values[k][i]
            });
            let reads = |a: usize, i: usize| {
                let arr = &arrays[a];
                (i >> arr.rho) < counts[arr.family]
                    && field_present(rfield[a], i & ((1 << arr.rho) - 1))
            };
            let slots_of = |a: usize| 1usize << (pi[arrays[a].family] + arrays[a].rho);
            let (readers, lookup_count) = table_readers(
                &lookup_arrays,
                |a| {
                    let widths = sealed
                        .lookups_of(&arrays, a)
                        .iter()
                        .filter(|(t, _)| *t == tid)
                        .map(|(_, tuple)| tuple.len())
                        .collect();
                    (arrays[a].name, widths)
                },
                |a| (0..slots_of(a)).filter(|&i| reads(a, i)).count(),
                tid,
                cells,
                "looked-up",
            );
            let found = oblivious_histogram::count(&table, readers.len(), lookup_count, |sink| {
                let mut key = Vec::with_capacity(cells * oblivious_histogram::FIELD_WORDS);
                for (g, &a) in readers.iter().enumerate() {
                    let lookups = sealed.lookups_of(&arrays, a);
                    for i in (0..slots_of(a)).filter(|&i| reads(a, i)) {
                        for (t, tuple) in lookups.iter() {
                            if *t != tid {
                                continue;
                            }
                            key.clear();
                            for lin in tuple {
                                let v = eval_lin(&arrays, &views, &pi, a, lin, i);
                                oblivious_histogram::push_field(&mut key, v);
                            }
                            sink(g, key.as_slice());
                        }
                    }
                }
            });
            if let Some(g) = found.missing.iter().position(|m| *m) {
                panic!(
                    "{}: a looked-up tuple is in table {tid}",
                    arrays[readers[g]].name
                );
            }
            let mut mult = vec![0u64; slots];
            for (&i, &m) in entries.iter().zip(&found.counts) {
                mult[i] = m;
            }
            // The multiplicities' width class from the lookup count, not from
            // the largest multiplicity: which entries the values hit is data,
            // and a width taken from it would move the column between width
            // classes (so the placement and the matrices) from one witness to
            // the next. A verifier slot taking either of two circuits relies
            // on one layout per circuit. Every lookup is in an entry here, so
            // this is the multiplicities' sum.
            let lookups_n = lookup_count as u64;
            let mbits = (64 - lookups_n.leading_zeros()).max(1) as u16;
            let wa = arrays.len();
            arrays.push(Array {
                name: "table helpers",
                family: fam,
                rho,
                r_count,
                fixed: false,
                lookups: Vec::new(),
                widths: vec![mbits, 255],
                rows: vec![[Vec::new(), Vec::new(), Vec::new()]],
                values: vec![
                    mult.iter().map(|m| F::from(*m)).collect(),
                    if pack {
                        unbuffered.insert((wa, 1));
                        Vec::new()
                    } else {
                        crate::kern::zeroed(slots)
                    },
                ],
            });
            phase2.push(vec![false, true]);
            rfield.push(fva);
            moved.push(vec![None; 2]);
            tables.push((va, tid, wa));
            // A link table's multiplicities follow the link phase's values.
            link_array.resize(arrays.len(), false);
            if link.tables.contains(&tid) {
                link_array[wa] = true;
            }
        }
        if !lookup_arrays.is_empty() || !exports.is_empty() {
            let mut sum: Lin<F> = Vec::new();
            for &(a, first, _) in &lookup_arrays {
                for k in 0..sealed.lookups_len(&arrays, a) {
                    sum.push(Term {
                        src: Src::All {
                            array: a,
                            cell: first + k,
                        },
                        coef: vec![F::ONE].into(),
                    });
                }
            }
            for &(_, _, wa) in &tables {
                sum.push(Term {
                    src: Src::All { array: wa, cell: 1 },
                    coef: vec![-F::ONE].into(),
                });
            }
            for wa in export_helpers.drain(..) {
                sum.push(Term {
                    src: Src::All { array: wa, cell: 1 },
                    coef: vec![-F::ONE].into(),
                });
            }
            pi.push(0);
            counts.push(1);
            arrays.push(Array {
                name: "lookup sum",
                family: pi.len() - 1,
                rho: 0,
                r_count: 1,
                fixed: false,
                lookups: Vec::new(),
                widths: Vec::new(),
                rows: vec![[sum, constant(vec![F::ONE]), Vec::new()]],
                values: Vec::new(),
            });
            phase2.push(Vec::new());
            rfield.push((0, 1, 1));
            moved.push(Vec::new());
        }
        heap_mark("logup");
        // The template rows keep their builders' spare capacity (about a
        // third of their term vectors' bytes): give it back. (A packed build
        // drops the vectors themselves below.)
        arrays.par_iter_mut().filter(|_| !pack).for_each(|arr| {
            for lin in arr.rows.iter_mut().flatten() {
                lin.shrink_to_fit();
            }
            for lin in arr
                .lookups
                .iter_mut()
                .flat_map(|(_, tuple)| tuple.iter_mut())
            {
                lin.shrink_to_fit();
            }
        });
        let (pi, counts) = (pi, counts);
        // (By value: a packed build takes the arrays' templates below.)
        let m_bits: Vec<usize> = arrays.iter().map(|arr| pi[arr.family] + arr.rho).collect();
        let m_of = |a: usize| m_bits[a];
        for (a, arr) in arrays.iter().enumerate() {
            assert_eq!(
                arr.values.len(),
                arr.cells(),
                "{}: values per cell",
                arr.name
            );
            for (k, v) in arr.values.iter().enumerate() {
                // (A packed build's lookup chunks and LogUp and table helper
                // columns, and no other, have no buffer.)
                assert!(
                    v.len() == 1 << m_of(a) || (v.is_empty() && unbuffered.contains(&(a, k))),
                    "{}: one value per instance",
                    arr.name
                );
            }
        }
        // Every link reads an instance of its target: a slot that is not one
        // holds a cell no row constrains.
        let check = |a: usize, t: TermView<'_, F>| {
            if let SrcView::Link { array, cell, map } = t.src {
                for r in 0..map.len(1 << arrays[a].rho) {
                    let Some(rr) = map.at(r) else { continue };
                    if field_present(rfield[a], r) && !bool::from(t.coef.at(r).is_zero()) {
                        assert!(
                            field_present(rfield[array], rr),
                            "{} reads {} cell {cell} at r {rr}, not an instance",
                            arrays[a].name,
                            arrays[array].name
                        );
                    }
                }
            }
        };
        for a in 0..arrays.len() {
            sealed.for_each_term(&arrays, a, &mut |t| check(a, t));
        }
        for (_, wa, _, tuple) in &exports {
            for t in tuple.iter().flatten() {
                check(*wa, TermView::of(t));
            }
        }
        // The rows per array and the lookups per lookup array: all that the
        // placement of the constraints, the layout and the witness need of
        // the templates.
        let row_counts: Vec<usize> = (0..arrays.len())
            .map(|a| sealed.rows_len(&arrays, a))
            .collect();
        let lookup_counts: Vec<usize> = lookup_arrays
            .iter()
            .map(|&(a, _, _)| sealed.lookups_len(&arrays, a))
            .collect();
        // A sealed build's templates are all packed from here on, before
        // the constraint blocks, the layout and the dense witness are
        // allocated.
        let packed = sealed.finish(&mut arrays);
        if packed.is_some() {
            // The builder rows freed along the way are small blocks: have
            // the allocator return their pages before the constraints, the
            // layout and the witness are allocated.
            crate::prof::release_free_memory();
            heap_mark("packed");
        }
        let present_rows: Vec<Vec<usize>> = (0..arrays.len())
            .map(|a| {
                let (rho, fam) = (arrays[a].rho, arrays[a].family);
                (0..1usize << m_of(a))
                    .filter(|i| {
                        (i >> rho) < counts[fam] && field_present(rfield[a], i & ((1 << rho) - 1))
                    })
                    .collect()
            })
            .collect();
        let (row_base, constraints) = place_constraints(&m_bits, &row_counts, &present_rows);
        if std::env::var("ZKS_CPLACE").is_ok() {
            let mut v = Vec::new();
            for (a, bases) in row_base.iter().enumerate() {
                let rows = &present_rows[a];
                for (j, &base) in bases.iter().enumerate() {
                    let end = base + rows.last().map_or(0, |i| i + 1);
                    v.push((base, 1usize << m_of(a), rows.len(), end, arrays[a].name, j));
                }
            }
            v.sort();
            for (base, size, n, end, name, j) in v {
                eprintln!(
                    "cblock base {base:7} size {size:6} present {n:6} end {end:7} {name} row {j}"
                );
            }
            eprintln!("constraint extent {constraints}");
        }
        for (arr, rows) in arrays.iter().zip(&row_counts) {
            assert!(
                !arr.fixed || *rows == 0,
                "{}: a constant column has no template rows",
                arr.name
            );
        }
        heap_mark("constraints");
        // Regions: 0 first phase, 1 second phase, 2 constant columns, 3 the
        // link phase (between the first and the second).
        let link_array = {
            let mut l = link_array;
            l.resize(arrays.len(), false);
            l
        };
        let collect_sizes = |region: usize| -> Vec<(usize, usize, usize, u16)> {
            let mut v: Vec<(usize, usize, usize, u16)> = arrays
                .iter()
                .enumerate()
                .flat_map(|(a, arr)| (0..arr.cells()).map(move |k| (a, k)))
                .filter(|&(a, k)| {
                    let r = if arrays[a].fixed {
                        2
                    } else if phase2[a][k] {
                        1
                    } else if link_array[a] {
                        3
                    } else {
                        0
                    };
                    r == region
                        && moved[a][k].is_none()
                        && !is_io.get(a).copied().unwrap_or(false)
                        && wallet.is_none_or(|(wa, _)| wa != a)
                })
                .map(|(a, k)| (a, k, m_of(a), arrays[a].widths[k]))
                .collect();
            v.sort_by_key(|(_, _, m, w)| (std::cmp::Reverse(*m), std::cmp::Reverse(*w)));
            v
        };
        let sizes = collect_sizes(0);
        let p2_sizes = collect_sizes(1);
        let fixed_sizes = collect_sizes(2);
        let link_sizes = collect_sizes(3);
        // A block claims only the stripes holding its array's present
        // instances: no row reads an absent instance with a nonzero
        // coefficient, so other blocks' cells may sit on the rest.
        // First-phase cells by width class: a row holds one class (it commits
        // at its widest cell); a class smaller than about a row joins the next
        // wider one. Second-phase cells are a class of their own.
        // `ZKS_CLASSES` (comma-separated bit bounds, the last 255) overrides
        // the classes.
        let classes: Vec<u16> = vec![1, 11, 20, 88, 180, 255];
        let classes = classes.as_slice();
        let class_of = |w: u16| {
            classes
                .iter()
                .position(|c| w <= *c)
                .unwrap_or(classes.len() - 1)
        };
        let mut class_map: Vec<usize> = (0..classes.len()).collect();
        let row_cells = 1usize << col_bits;
        let mut class_cells = vec![0usize; classes.len()];
        for &(_, _, m, w) in &sizes {
            class_cells[class_map[class_of(w)]] += 1usize << m;
        }
        for i in 0..classes.len() - 1 {
            if class_cells[i] < row_cells {
                class_cells[i + 1] += std::mem::take(&mut class_cells[i]);
                for x in class_map.iter_mut().filter(|x| **x == i) {
                    *x = i + 1;
                }
            }
        }
        let p1_list: Vec<(usize, usize, usize, u16, u8)> = sizes
            .iter()
            .map(|&(a, k, m, w)| (a, k, m, w, 1 + class_map[class_of(w)] as u8))
            .collect();
        // Link-phase cells: a class of their own, on the rows after the first
        // phase's.
        let link_list: Vec<(usize, usize, usize, u16, u8)> = link_sizes
            .iter()
            .map(|&(a, k, m, w)| (a, k, m, w, 3 + classes.len() as u8))
            .collect();
        // Second-phase cells: helpers committed by value on rows of their own
        // first, then the rest.
        // (Arrays added after the lookups, the tables' helpers among them,
        // have no by-value cells.)
        // Only when they fill at least two rows: a row is summed by value at
        // three or more cells per distinct value (`spartan::grouped_row_sum`),
        // and a short class only spreads the second phase over more rows.
        let by_value_of = |a: usize, k: usize| {
            by_value
                .get(a)
                .and_then(|v| v.get(k))
                .copied()
                .unwrap_or(false)
        };
        let by_value_cells: usize = p2_sizes
            .iter()
            .filter(|&&(a, k, _, _)| by_value_of(a, k))
            .map(|&(a, _, _, _)| present_rows[a].len())
            .sum();
        let split = by_value_cells >= 2usize << col_bits;
        let is_by_value = |a: usize, k: usize| !split || by_value_of(a, k);
        let p2_list: Vec<(usize, usize, usize, u16, u8)> = p2_sizes
            .iter()
            .filter(|&&(a, k, _, _)| is_by_value(a, k))
            .map(|&(a, k, m, w)| (a, k, m, w, 1 + classes.len() as u8))
            .collect();
        let p2_rest: Vec<(usize, usize, usize, u16, u8)> = p2_sizes
            .iter()
            .filter(|&&(a, k, _, _)| !is_by_value(a, k))
            .map(|&(a, k, m, w)| (a, k, m, w, 2 + classes.len() as u8))
            .collect();
        let fixed_list: Vec<(usize, usize, usize, u16, u8)> = fixed_sizes
            .iter()
            .map(|&(a, k, m, w)| (a, k, m, w, 1))
            .collect();
        let mut blocks: Vec<Vec<Block>> = arrays
            .iter()
            .map(|arr| {
                vec![
                    Block {
                        base: 0,
                        lo: 0,
                        hi: 0
                    };
                    arr.cells()
                ]
            })
            .collect();
        let sx = constraints.next_power_of_two().trailing_zeros() as usize;
        if let Some(t) = target {
            assert!(
                sx <= t.sx,
                "{label}: 2^{sx} constraints fit the target's 2^{}",
                t.sx
            );
        }
        let sx = target.map_or(sx, |t| t.sx);
        let p1_min = target.map_or(0, |t| t.p1);
        let pl_min = target.map_or(0, |t| t.pl);
        // The fixed rows the constants need (a target may ask for more).
        let mut natural_fixed;
        let mut fixed_rows;
        let mut p1_rows;
        let pl_rows;
        let p2_rows;
        let mut row_bits = target.map_or(2, |t| t.row_bits);
        let stripe_c;
        let (shape, bounds) = 'shape: loop {
            let s = Shape {
                label,
                sx,
                row_bits,
                col_bits,
                k: GROUP,
            };
            // The last MASK_COLS active columns of some rows hold the masking
            // values: no stripe reaches them.
            let active = s.cols() - s.tail_len() - crate::r1cs::MASK_COLS;
            // Stripes of 2^c columns: narrow stripes waste less of a block's
            // last, partly present row (at most 128 stripes).
            let stripe_bits = 10usize;
            let c = (active.ilog2() as usize)
                .min(stripe_bits)
                .max((active >> 7).max(1).next_power_of_two().trailing_zeros() as usize);
            let max_g = (active >> c).ilog2() as usize;
            let claims_v: Vec<Vec<Claim>> = present_rows
                .iter()
                .enumerate()
                .map(|(a, present)| claims(present, m_of(a), c, max_g))
                .collect();
            // Constant columns on rows of their own, moved to the end: their
            // height is a multiple of their tallest block's, so the move keeps
            // every block aligned.
            let mut frows_ = Rows::default();
            let all = (usize::MAX, usize::MAX);
            let (ef, xf) = if fixed_list.is_empty() {
                (0, 0)
            } else {
                place(
                    &fixed_list,
                    &claims_v,
                    0,
                    all,
                    col_bits,
                    active,
                    c,
                    &mut frows_,
                    &mut blocks,
                )
                .expect("unbounded")
            };
            let tallest = fixed_sizes
                .iter()
                .map(|&(a, k, m, _)| {
                    if m > blocks[a][k].lo {
                        1usize << (m - blocks[a][k].lo)
                    } else {
                        1
                    }
                })
                .max()
                .unwrap_or(1);
            let frows = ef.max(xf).div_ceil(tallest) * tallest;
            natural_fixed = frows;
            // At a target layout, more fixed rows than the constants need:
            // the constants keep the first rows of the fixed region (moved
            // by a multiple of their tallest block, so still aligned) and the
            // rest get a padding constant below.
            let room = match target {
                Some(t) => {
                    let room = t.fixed - wallet_rows;
                    assert!(
                        frows <= room && room % tallest == 0,
                        "{label}: {frows} fixed rows (blocks of {tallest}) fit the target's {room} (besides its wallet rows)"
                    );
                    room
                }
                None => frows,
            };
            // The wallet rows sit just before the constants' rows.
            let frows = room + wallet_rows;
            if frows < s.rows() {
                // A tighter occupied-row limit can only reject a placement.
                // If any candidate fits it, the earliest-ending candidate
                // also fits, with identical ties. Inductively every successful
                // limit gives the same blocks, so place each shape once.
                let attempt =
                    |blocks: &mut Vec<Vec<Block>>| -> Option<(Rows, usize, usize, usize)> {
                        let limits = (s.rows() - frows, s.rows());
                        let mut rows = Rows::default();
                        // Classes on bands of rows, narrowest first.
                        let (mut e1, mut x1) = (0, 0);
                        for class in 1..=classes.len() as u8 {
                            let list: Vec<_> =
                                p1_list.iter().copied().filter(|e| e.4 == class).collect();
                            if !list.is_empty() {
                                let (e, x) = place(
                                    &list, &claims_v, e1, limits, col_bits, active, c, &mut rows,
                                    blocks,
                                )?;
                                e1 = e;
                                x1 = x1.max(x);
                            }
                        }
                        let p1 = e1.max(1).max(p1_min);
                        // The link phase, from the first phase's end.
                        let (el, xl) = if link_list.is_empty() {
                            (p1, p1)
                        } else {
                            place(
                                &link_list, &claims_v, p1, limits, col_bits, active, c, &mut rows,
                                blocks,
                            )?
                        };
                        let el = el.max(p1 + pl_min);
                        let (e2, x2) = if p2_list.is_empty() {
                            (el, el)
                        } else {
                            place(
                                &p2_list, &claims_v, el, limits, col_bits, active, c, &mut rows,
                                blocks,
                            )?
                        };
                        let (e2, x2) = if p2_rest.is_empty() {
                            (e2, x2)
                        } else {
                            let (e, x) = place(
                                &p2_rest, &claims_v, e2, limits, col_bits, active, c, &mut rows,
                                blocks,
                            )?;
                            (e, x2.max(x))
                        };
                        (x1.max(xl).max(x2) <= s.rows()).then_some((rows, p1, el, e2))
                    };
                if let Some((rows, p1, el, e2)) = attempt(&mut blocks) {
                    let shift = (s.rows() - room) * s.cols();
                    for &(a, k, _, _) in &fixed_sizes {
                        blocks[a][k].base += shift;
                    }
                    fixed_rows = frows;
                    p1_rows = p1;
                    pl_rows = el - p1;
                    p2_rows = e2 - el;
                    let mut b = rows.bounds;
                    b.resize(s.rows(), 1);
                    for x in b.iter_mut() {
                        *x = (*x).max(1);
                    }
                    for r in s.rows() - frows..s.rows() {
                        b[r] = 255;
                    }
                    stripe_c = c;
                    break 'shape (s, b);
                }
            }
            row_bits += 1;
        };
        let _ = (&mut fixed_rows, &mut p1_rows);
        if let Some(t) = target {
            let got = Layout {
                sx: shape.sx,
                row_bits: shape.row_bits,
                p1: p1_rows,
                pl: pl_rows,
                fixed: fixed_rows,
            };
            assert_eq!(got, t, "{label}: built at the target layout");
        }
        for &(a, off) in &io_arrays {
            let m = m_of(a);
            blocks[a][0] = Block {
                base: (1usize << shape.sw()) + off,
                lo: m,
                hi: shape.col_bits,
            };
        }
        if let Some((wa, _)) = wallet {
            let m = m_of(wa);
            let base = (shape.rows() - fixed_rows) * shape.cols();
            assert!(
                (arrays[wa].cells() << m) <= shape.active_cols(),
                "{label}: the wallet row holds its array"
            );
            for (k, b) in blocks[wa].iter_mut().enumerate() {
                *b = Block {
                    base: base + (k << m),
                    lo: m,
                    hi: shape.col_bits,
                };
            }
        }
        // Check the actual row placement that commitment and transcript replay use.
        // Copy entries and lookup tables both put multiplicity in column 0 and
        // the rational-function helper in column 1.
        let second_phase =
            (p1_rows + pl_rows) * shape.cols()..(p1_rows + pl_rows + p2_rows) * shape.cols();
        for a in tables
            .iter()
            .map(|&(_, _, a)| a)
            .chain(exports.iter().map(|&(_, a, _, _)| a))
        {
            logup_phases::check_committed_columns(&blocks[a], &present_rows[a], &second_phase);
        }
        // Every block is aligned: its base has no bit where an instance bit
        // lands (the matrix evaluation factors on exactly that).
        for (a, arr) in arrays.iter().enumerate() {
            for (k, b) in blocks[a]
                .iter()
                .enumerate()
                .filter(|(k, _)| moved[a][*k].is_none())
            {
                for t in 0..m_of(a) {
                    assert_eq!(
                        (b.base >> b.wbit(t)) & 1,
                        0,
                        "{} cell {k}: block aligned",
                        arr.name
                    );
                }
            }
        }
        if std::env::var("ZKS_PLACE").is_ok() {
            // Placement dump: per region, each block's rows, stripes and use.
            let cols = shape.cols();
            for (region, list) in [(0usize, &sizes), (1, &p2_sizes), (2, &fixed_sizes)] {
                let mut v: Vec<(usize, usize, String)> = list
                    .iter()
                    .map(|&(a, k, m, wd)| {
                        let b = &blocks[a][k];
                        let (row, col) = (b.base / cols, b.base % cols);
                        let h = if m > b.lo { 1usize << (m - b.lo) } else { 1 };
                        let wcols = 1usize << b.lo.min(shape.col_bits);
                        let present = present_rows[a].len();
                        // Positions the block claims: its marked rows' stripes
                        // (a block below one stripe row claims its own cells).
                        let marked: HashSet<usize> = present_rows[a].iter().map(|&i| b.index(i) >> stripe_c).collect();
                        let claimed = if m >= stripe_c { marked.len() << stripe_c } else { 1usize << m };
                        // The fewest positions any choice of column bits would
                        // claim (the low bits of p, of r mod 2^sigma and of
                        // r >> sigma, each a prefix field).
                        let rho = arrays[a].rho;
                        let (sigma, inner, outer) = rfield[a];
                        let fields = [(m - rho, counts[arrays[a].family].max(1)), (sigma, inner), (rho - sigma, outer)];
                        let mut best = usize::MAX;
                        if m >= stripe_c {
                            for ap in 0..=fields[0].0.min(stripe_c) {
                                for asg in 0..=fields[1].0.min(stripe_c - ap) {
                                    let aj = stripe_c - ap - asg;
                                    if aj > fields[2].0 {
                                        continue;
                                    }
                                    let cells = fields[0].1.div_ceil(1 << ap) * fields[1].1.div_ceil(1 << asg) * fields[2].1.div_ceil(1 << aj);
                                    best = best.min(cells << stripe_c);
                                }
                            }
                        } else {
                            best = 1usize << m;
                        }
                        (row, col, format!("r{region} row {row:3}+{h:<3} col {col:5}+{wcols:<6} m {m:2} w {wd:3} {:>28} cell {k:2} present {present}/{} claimed {claimed} best {best}", arrays[a].name, 1usize << m))
                    })
                    .collect();
                v.sort();
                for (_, _, line) in v {
                    eprintln!("{line}");
                }
            }
        }
        if std::env::var("ZKS_PLACE").is_ok() {
            // Per row: present cells and the row's bound.
            let mut per_row = vec![0usize; shape.rows()];
            for (a, arr) in arrays
                .iter()
                .enumerate()
                .filter(|(a, _)| !is_io.get(*a).copied().unwrap_or(false))
            {
                for k in (0..arr.cells()).filter(|k| moved[a][*k].is_none()) {
                    for &i in &present_rows[a] {
                        per_row[blocks[a][k].index(i) / shape.cols()] += 1;
                    }
                }
            }
            for (r, n) in per_row.iter().enumerate() {
                eprintln!("row {r:3}: {n:6} present cells, bound {}", bounds[r]);
            }
        }
        // The row and width plans have served their last reader. Release
        // their buffers before allocating any private witness rows.
        drop((sizes, link_sizes, p2_sizes, fixed_sizes));
        drop((p1_list, link_list, p2_list, p2_rest, fixed_list));
        heap_mark("layout");
        let cols = shape.cols();
        // Only the public layout decides which pages to touch and which rows
        // the prover may skip. A present private zero is written just like any
        // other scalar. Structural holes can keep their demand-zero pages.
        // A primary proof writes placed cells directly into layout-indexed rows;
        // dense builders record the same placement and row fill.
        // Tests account the witness by the pages written (`prof::counted`):
        // a large Pasta witness is zero-allocated on demand-zero pages.
        #[cfg(test)]
        let lazy = {
            use std::any::TypeId;
            let bytes = shape.rows() * cols * size_of::<F>();
            let lazy = [
                TypeId::of::<iroha_pasta::Fp>(),
                TypeId::of::<iroha_pasta::Fq>(),
            ]
            .contains(&TypeId::of::<F>())
                && bytes >= 1 << 20
                && indexed.is_none();
            if lazy {
                crate::prof::counted::Untouched::announce(bytes);
            }
            lazy
        };
        let cells = shape.rows() * cols;
        let mut w: Vec<F> = if indexed.is_none() {
            crate::kern::zeroed(cells)
        } else {
            Vec::new()
        };
        #[cfg(test)]
        let mut untouched = lazy.then(|| {
            crate::prof::counted::Untouched::new(w.as_ptr().cast(), w.len() * size_of::<F>())
        });
        let mut written = vec![false; shape.rows()];
        // Every present cell has a position of its own.
        let mut taken = vec![0u64; (shape.rows() * cols).div_ceil(64)];
        // LogUp creates these columns as public zero placeholders. Instantiate
        // computes their first values after the verifier challenges exist.
        // Keep the placement check for each cell without dirtying its original
        // witness page before the prover takes ownership of the row.
        let mut helper_columns = HashSet::new();
        for (&(a, first, _), count) in lookup_arrays.iter().zip(&lookup_counts) {
            helper_columns.extend((first..first + count).map(|k| (a, k)));
        }
        helper_columns.extend(tables.iter().map(|&(_, _, wa)| (wa, 1)));
        helper_columns.extend(exports.iter().map(|(_, wa, _, _)| (*wa, 1)));
        let padding = shape.rows() - fixed_rows + wallet_rows + natural_fixed;
        let fill_for = |written: &[bool]| {
            (0..shape.rows())
                .map(|r| {
                    if r >= padding {
                        RowFill::Unit
                    } else if written[r] {
                        RowFill::Values
                    } else {
                        RowFill::Zero
                    }
                })
                .collect::<Vec<_>>()
        };
        // Rank each row's occupied columns before writing private values.
        // The present-instance lists, moves, helper columns and padding are public.
        if indexed.is_some() {
            for (a, arr) in arrays.iter().enumerate() {
                if is_io.get(a).copied().unwrap_or(false) {
                    continue;
                }
                for k in (0..arr.cells()).filter(|k| moved[a][*k].is_none()) {
                    let authored = !helper_columns.contains(&(a, k));
                    for &i in &present_rows[a] {
                        let x = blocks[a][k].index(i);
                        let mask = 1 << (x & 63);
                        assert_eq!(
                            taken[x >> 6] & mask,
                            0,
                            "{} cell {k}: position {x} taken twice",
                            arr.name
                        );
                        taken[x >> 6] |= mask;
                        written[x / cols] |= authored;
                    }
                }
            }
            for r in padding..shape.rows() {
                assert!(
                    !written[r],
                    "{label}: a padding fixed row holds no constant"
                );
                taken[(r * cols) >> 6] |= 1;
            }
        }
        // Only the endpoints are needed to check the final physical addresses.
        let endpoints: Vec<_> = present_rows
            .into_iter()
            .map(|rows| rows.first().copied().zip(rows.last().copied()))
            .collect();
        if let Some(output) = indexed.as_deref_mut() {
            output.allocate(cols, shape.active_cols(), &taken, &fill_for(&written));
        }
        // An array is placed with the lookup chunks that read its columns,
        // and its values are released after both.
        let mut chunks_of: Vec<Vec<usize>> = vec![Vec::new(); arrays.len()];
        for a in 0..arrays.len() {
            if let Some(view) = views.of(a) {
                chunks_of[view.source].push(a);
            }
        }
        for owner in 0..arrays.len() {
            if is_io.get(owner).copied().unwrap_or(false) || views.of(owner).is_some() {
                continue;
            }
            for a in std::iter::once(owner).chain(chunks_of[owner].iter().copied()) {
                let arr = &arrays[a];
                let (rho, fam) = (arr.rho, arr.family);
                for k in (0..arr.cells()).filter(|k| moved[a][*k].is_none()) {
                    let deferred = helper_columns.contains(&(a, k));
                    if deferred && indexed.is_some() {
                        // The public placement pass already reserved these
                        // cells. Their first values depend on later challenges.
                        continue;
                    }
                    for i in 0..1usize << m_bits[a] {
                        if (i >> rho) < counts[fam]
                            && field_present(rfield[a], i & ((1 << rho) - 1))
                        {
                            let x = blocks[a][k].index(i);
                            if indexed.is_none() {
                                let mask = 1 << (x & 63);
                                assert_eq!(
                                    taken[x >> 6] & mask,
                                    0,
                                    "{} cell {k}: position {x} taken twice",
                                    arr.name
                                );
                                taken[x >> 6] |= mask;
                            }
                            if !deferred {
                                let value = views.value(&arrays, a, k, i);
                                if let Some(output) = indexed.as_deref_mut() {
                                    output.write(x, value);
                                } else {
                                    w[x] = value;
                                    written[x / cols] = true;
                                }
                                #[cfg(test)]
                                if let Some(pages) = &mut untouched {
                                    pages.write(x * size_of::<F>());
                                }
                            }
                        } else if !deferred {
                            assert!(
                                bool::from(views.value(&arrays, a, k, i).is_zero()),
                                "{}: an absent instance holds zero",
                                arr.name
                            );
                        }
                    }
                }
            }
            for a in std::iter::once(owner).chain(chunks_of[owner].iter().copied()) {
                if !arrays[a].fixed {
                    release(&mut arrays[a].values);
                }
            }
        }
        if crate::prof::memory_enabled() {
            // Measurement: how much of the dense witness a present cell
            // touches, by 16 KiB page (public layout only).
            let per_page = (16 << 10) / size_of::<F>().max(1);
            let cells: usize = taken.iter().map(|w| w.count_ones() as usize).sum();
            let pages = (shape.rows() * cols).div_ceil(per_page);
            let touched = (0..pages)
                .filter(|&page| {
                    let (lo, hi) = (
                        page * per_page,
                        ((page + 1) * per_page).min(shape.rows() * cols),
                    );
                    (lo..hi).step_by(64).any(|x| {
                        let word = taken[x / 64];
                        let bits = (hi - x).min(64);
                        let mask = if bits == 64 {
                            u64::MAX
                        } else {
                            (1u64 << bits) - 1
                        };
                        word & mask != 0
                    })
                })
                .count();
            println!(
                "witness layout {label}: {cells} present of {} positions; {touched} of {pages} 16 KiB pages hold a present cell",
                shape.rows() * cols
            );
        }
        heap_mark("witness");
        // Reserved ordinary IO has one deterministic reconstruction. Concrete
        // relation outputs below replace their declared slots.
        let mut io = vec![F::ZERO; io_len];
        if !io.is_empty() {
            io[0] = F::ONE;
        }
        let _ = seed;
        // Early io arrays (not late io): their values are public inputs at
        // their io indices.
        let late_slots: HashSet<usize> = late_io.iter().map(|x| x.0).collect();
        for &(a, off) in &io_arrays {
            if late_slots.contains(&off) || link_slots.contains(&off) {
                continue;
            }
            for i in 0..arrays[a].r_count {
                if io.len() <= off + i {
                    io.resize(off + i + 1, F::ZERO);
                }
                io[off + i] = arrays[a].values[0][i];
            }
        }
        let cols_n = shape.cols();
        // A fixed row past the constants' (a target layout's padding) holds
        // a 1 in its first column, read by no constraint, so that its
        // commitment is a generator, not the identity (which no verifier
        // takes as an input point).
        for r in padding..shape.rows() {
            assert!(
                !written[r],
                "{label}: a padding fixed row holds no constant"
            );
            if indexed.is_none() {
                w[r * cols_n] = F::ONE;
            }
            #[cfg(test)]
            if let Some(pages) = &mut untouched {
                pages.write(r * cols_n * size_of::<F>());
            }
            // Placed like a cell, so a dense-account caller's padding row
            // keeps its 1 when the prover indexes its witness by layout.
            taken[(r * cols_n) >> 6] |= 1;
        }
        // The fixed tail as its nonzero runs (padding rows hold one entry,
        // read without touching their zero pages).
        let tail = (shape.rows() - fixed_rows + wallet_rows) * cols_n;
        let fixed_values = fixed_runs(cells - tail, |i| {
            let x = tail + i;
            let r = x / cols_n;
            if r >= padding || !written[r] {
                if r >= padding && x % cols_n == 0 {
                    F::ONE
                } else {
                    F::ZERO
                }
            } else {
                indexed
                    .as_deref()
                    .map_or_else(|| w[x], |output| output.read(x))
            }
        });
        let _ = n_user;
        let circuit = UniformCircuit {
            verifier_only: None,
            label,
            arrays,
            packed,
            pi,
            counts,
            shape,
            io_len,
            constraints,
            product_masks,
            row_base,
            blocks,
            bounds,
            presence: taken,
            fixed_rows,
            fixed_values,
            wallet_rows,
            wallet_io: wallet.map(|(_, io)| io),
            phase2,
            lookup_arrays,
            tables,
            ch_rows,
            ch_fill: challenge.fill,
            io_arrays,
            late_io,
            exports,
            lookup_mask,
            lookup_mask_col,
            copy_exports: copies
                .exports
                .into_iter()
                .map(|e| (e.array, e.tuple))
                .collect(),
            copy_imports: copies
                .imports
                .into_iter()
                .map(|im| (im.array, im.tuple, im.from))
                .collect(),
            index_arrays,
            p1_rows,
            pl_rows,
            p2_rows,
            link_tables: link.tables.clone(),
            link_fill: link.fill,
            link_io: link.io.clone(),
            link_io_values: link.io_values,
            link_binding: link.binding.clone(),
            rfield,
            moved,
            split_of,
            gather: OnceLock::new(),
            symbolic: OnceLock::new(),
            readers: OnceLock::new(),
            m_plans: OnceLock::new(),
            plan: OnceLock::new(),
            mounted: None,
        };
        // Check the final physical address of every declared column, including
        // cells rewritten into chunks. Within one post-split family the block
        // address is monotone in the instance index, also after chunk mapping.
        let first_end = p1_rows * shape.cols();
        let witness_end = shape.rows() * shape.cols();
        let fixed_start = (shape.rows() - fixed_rows) * shape.cols();
        for (a, array) in circuit.arrays.iter().enumerate() {
            let Some((lo, hi)) = endpoints[a] else {
                continue;
            };
            for k in 0..array.cells() {
                let region = if circuit.phase2[a][k] {
                    second_phase.clone()
                } else if is_io.get(a) == Some(&true) {
                    witness_end..2 * witness_end
                } else if array.fixed || wallet.is_some_and(|(wa, _)| wa == a) {
                    fixed_start..witness_end
                } else if link_array[a] {
                    first_end..second_phase.start
                } else {
                    0..first_end
                };
                assert!(
                    region.contains(&circuit.cell_index(a, k, lo))
                        && region.contains(&circuit.cell_index(a, k, hi)),
                    "{label}: {} column {k} must be in its committed phase",
                    array.name
                );
            }
        }
        let fill = fill_for(&written);
        heap_mark("end");
        if let Some(m) = heap_marks {
            let m = m.into_inner();
            println!(
                "build heap {label} MB: {}",
                m.iter()
                    .map(|(n, b)| format!("{n} {:.0}", *b as f64 / 1e6))
                    .collect::<Vec<_>>()
                    .join(", ")
            );
            #[cfg(test)]
            if let Some(pages) = &untouched {
                println!(
                    "witness pages {label}: {} B written of {} B",
                    pages.written_bytes(),
                    w.len() * size_of::<F>()
                );
            }
        }
        (
            circuit,
            Instance { io },
            indexed.is_none().then_some(Witness { w }),
            fill,
        )
    }

    /// The (array, template row, instance) owning constraint row `x`.
    #[cfg(test)]
    pub fn row_owner(&self, x: usize) -> Option<(usize, usize, usize)> {
        for (a, bases) in self.row_base.iter().enumerate() {
            for (j, b) in bases.iter().enumerate() {
                if x >= *b && x < b + (1usize << self.m(a)) && self.present(a, x - b) {
                    return Some((a, j, x - b));
                }
            }
        }
        None
    }

    /// Whether the circuit runs LogUp (lookups or copy-table entries).
    fn logup(&self) -> bool {
        if let Some((challenges, _)) = self.verifier_only {
            return challenges != 0;
        }
        !self.lookup_arrays.is_empty() || !self.exports.is_empty() || !self.ch_rows.is_empty()
    }

    /// The entry array of export site `e` (cells: multiplicity, helper).
    #[cfg(test)]
    pub fn export_array(&self, e: usize) -> usize {
        self.exports[e].1
    }

    /// The index column array of site array `a` (one cell per site: its
    /// exports, then its imports, in declaration order).
    #[cfg(test)]
    pub fn index_array(&self, a: usize) -> Option<usize> {
        self.index_arrays
            .iter()
            .find(|(s, _)| *s == a)
            .map(|(_, x)| *x)
    }

    /// Copy-argument size: export entries and reads over present instances.
    pub fn copy_counts(&self) -> (usize, usize) {
        let entries = self
            .copy_exports
            .iter()
            .map(|(a, _)| self.instances(*a))
            .sum();
        let reads = self
            .copy_imports
            .iter()
            .map(|(a, _, from)| {
                (0..from.len())
                    .filter(|i| self.present(*a, *i) && from[*i].is_some())
                    .count()
            })
            .sum();
        (entries, reads)
    }

    /// The gather of `Az, Bz, Cz` (structure only, from the symbolic rows):
    /// one job per template row and matrix, writing that row block. A proof
    /// builds its own and drops it after the outer rounds.
    fn gather_jobs(&self) -> Vec<GatherJob> {
        let mut jobs = Vec::new();
        for a in 0..self.arrays.len() {
            for j in 0..self.template_rows(a) {
                for mat in 0..3 {
                    jobs.push(GatherJob {
                        a,
                        j,
                        mat,
                        base: self.row_base[a][j],
                    });
                }
            }
        }
        jobs
    }

    /// [`Self::gather_jobs`] retained with the circuit (measurement).
    #[cfg(test)]
    fn gather_plan(&self) -> &Vec<GatherJob> {
        self.gather.get_or_init(|| self.gather_jobs())
    }

    /// A gather job's terms, targets and sum terms.
    fn job_terms(&self, g: &GatherJob) -> JobTerms<'_, F> {
        let sw = self.shape.sw();
        let arr = &self.arrays[g.a];
        let lin = self.sym_lin(g.a, g.j, g.mat);
        let mut targets = Vec::with_capacity(lin.len());
        let mut sums = Vec::new();
        for (ti, (term, _)) in lin.iter().enumerate() {
            let target = match term.src {
                SrcView::One => Some(GatherTarget {
                    base: 1 << sw,
                    lo: 0,
                    hi: 0,
                    rho: 0,
                    carry: false,
                }),
                SrcView::Own(k) => {
                    let b = &self.blocks[g.a][k];
                    Some(GatherTarget {
                        base: b.base,
                        lo: b.lo,
                        hi: b.hi,
                        rho: arr.rho,
                        carry: true,
                    })
                }
                SrcView::Link { array, cell, .. } => {
                    let b = &self.blocks[array][cell];
                    Some(GatherTarget {
                        base: b.base,
                        lo: b.lo,
                        hi: b.hi,
                        rho: self.arrays[array].rho,
                        carry: !self.global(array),
                    })
                }
                SrcView::All { .. } => {
                    sums.push(ti);
                    None
                }
            };
            targets.push(target);
        }
        JobTerms { lin, targets, sums }
    }

    /// [`Self::ypos`] for a term as the prover reads it.
    fn ypos_view(&self, a: usize, src: SrcView<'_>, i: usize) -> Option<usize> {
        match src {
            SrcView::One => Some(1 << self.shape.sw()),
            SrcView::Own(k) => Some(self.blocks[a][k].index(i)),
            SrcView::Link { array, cell, map } => {
                let rho = self.arrays[a].rho;
                let (p, r) = (i >> rho, i & ((1 << rho) - 1));
                let p = if self.global(array) { 0 } else { p };
                map.at(r)
                    .map(|rr| self.blocks[array][cell].index((p << self.arrays[array].rho) | rr))
            }
            SrcView::All { .. } => None,
        }
    }

    fn ypos(&self, a: usize, src: &Src, i: usize) -> Option<usize> {
        match src {
            Src::One => Some(1 << self.shape.sw()),
            Src::Own(k) => Some(self.blocks[a][*k].index(i)),
            Src::Link { array, cell, map } => {
                let rho = self.arrays[a].rho;
                let (p, r) = (i >> rho, i & ((1 << rho) - 1));
                let p = if self.global(*array) { 0 } else { p };
                map[r]
                    .map(|rr| self.blocks[*array][*cell].index((p << self.arrays[*array].rho) | rr))
            }
            Src::All { .. } => None,
        }
    }

    /// Template terms (LogUp rows written over their challenge factors) and
    /// the compiled matrix evaluation's products of two slots: what the next
    /// proof's verifier synthesizes, one constraint each.
    /// Whether cell `k` of array `a` has its own block (not moved to a chunk array).
    pub fn cell_placed(&self, a: usize, k: usize) -> bool {
        self.moved[a][k].is_none() && !self.is_io(a)
    }

    /// The region of cell `k` of array `a`: 0 first phase, 1 second, 2 constant.
    pub fn cell_region(&self, a: usize, k: usize) -> usize {
        if self.arrays[a].fixed {
            2
        } else if self.phase2[a][k] {
            1
        } else {
            0
        }
    }

    /// Committed entries per width class (the variable-time Pixel model's
    /// commit input, measurement only): first-phase rows count their nonzero
    /// values at the row's bound, second-phase rows their present helper
    /// cells at full width; constant rows are the key's. It reads witness
    /// values; the prover never calls it. Its Pippenger commit skips zero
    /// digits, so zero entries cost no additions.
    pub fn width_classes(&self, w: &[F]) -> BTreeMap<u16, usize> {
        let (cols, active) = (self.shape.cols(), self.shape.active_cols());
        let mut out: BTreeMap<u16, usize> = BTreeMap::new();
        for r in 0..self.p1_rows {
            let n = w[r * cols..r * cols + active]
                .iter()
                .filter(|x| !bool::from(x.is_zero()))
                .count();
            *out.entry(self.bounds[r] as u16).or_insert(0) += n;
        }
        let helpers: usize = self
            .arrays
            .iter()
            .enumerate()
            .map(|(a, arr)| {
                (0..arr.cells())
                    .filter(|k| self.moved[a][*k].is_none() && self.phase2[a][*k])
                    .count()
                    * self.instances(a)
            })
            .sum();
        *out.entry(255).or_insert(0) += helpers;
        out
    }

    /// The layout a verifier of this circuit's proofs depends on.
    pub fn layout(&self) -> Layout {
        Layout {
            sx: self.shape.sx,
            row_bits: self.shape.row_bits,
            p1: self.p1_rows,
            pl: self.pl_rows,
            fixed: self.fixed_rows,
        }
    }

    /// The link phase's rows.
    pub fn link_phase_rows(&self) -> usize {
        self.pl_rows
    }

    /// Counts the link tables' multiplicities from the witness (after the
    /// link phase's fill), obliviously as the build counts the others: the
    /// link phase's tuples are private.
    fn recount_link_tables<W: Cells<F> + ?Sized>(&self, w: &mut W) {
        for &(va, tid, wa) in self
            .tables
            .iter()
            .filter(|t| self.link_tables.contains(&t.1))
        {
            let entries: Vec<usize> = (0..1usize << self.m(va))
                .filter(|i| self.present(va, *i))
                .collect();
            let (cells, fixed) = (self.arrays[va].cells(), self.arrays[va].fixed);
            let table = oblivious_histogram::Table::gather(cells, &entries, fixed, |k, i| {
                w.cell(self.blocks[va][k].index(i))
            });
            // An array's lookups into this table, in lookup order.
            let into_table = |a: usize| {
                (0..self.template_lookups(a)).filter(move |lj| self.lookup_id(a, *lj) == tid)
            };
            let (readers, lookup_count) = table_readers(
                &self.lookup_arrays,
                |a| {
                    let widths = into_table(a).map(|lj| self.lookup_width(a, lj)).collect();
                    (self.arrays[a].name, widths)
                },
                |a| self.instances(a),
                tid,
                cells,
                "link-phase",
            );
            let found = oblivious_histogram::count(&table, readers.len(), lookup_count, |sink| {
                let mut key = Vec::with_capacity(cells * oblivious_histogram::FIELD_WORDS);
                for (g, &a) in readers.iter().enumerate() {
                    for i in (0..1usize << self.m(a)).filter(|i| self.present(a, *i)) {
                        for lj in into_table(a) {
                            key.clear();
                            for k in 0..self.lookup_width(a, lj) {
                                let v = self.lookup_value(&*w, a, lj, k, i);
                                oblivious_histogram::push_field(&mut key, v);
                            }
                            sink(g, key.as_slice());
                        }
                    }
                }
            });
            if let Some(g) = found.missing.iter().position(|m| *m) {
                panic!(
                    "{}: a link-phase tuple is in table {tid}",
                    self.arrays[readers[g]].name
                );
            }
            for (&i, &m) in entries.iter().zip(&found.counts) {
                w.set_cell(self.blocks[wa][0].index(i), F::from(m));
            }
        }
    }

    /// Witness rows: first phase, second phase, constant columns.
    pub fn regions(&self) -> (usize, usize, usize) {
        (self.p1_rows, self.p2_rows, self.fixed_rows)
    }

    pub fn template_size(&self) -> (usize, usize) {
        let terms = self
            .symbolic_rows()
            .iter()
            .flatten()
            .map(|r| r[0].len() + r[1].len() + r[2].len())
            .sum();
        (terms, self.plan().muls)
    }

    /// One array's template terms and the products of two slots of its own
    /// compiled evaluation (factors it shares with other arrays included).
    pub fn array_size(&self, a: usize) -> (usize, usize) {
        let terms = self.symbolic_rows()[a]
            .iter()
            .map(|r| r[0].len() + r[1].len() + r[2].len())
            .sum();
        (terms, self.compile(Some(a)).muls)
    }

    /// The symbolic rows, built once per circuit.
    fn symbolic(&self) -> &SymbolicRows {
        self.symbolic.get_or_init(|| {
            // The same replacements, in the same order, as `symbolic_rows`.
            let mut kinds: SymbolicRows = (0..self.arrays.len())
                .map(|a| vec![RowKind::Plain; self.template_rows(a)])
                .collect();
            for &(a, first_cell, first_row) in &self.lookup_arrays {
                for j in 0..self.template_lookups(a) {
                    kinds[a][first_row + j] = RowKind::Lookup(j, first_cell);
                }
            }
            for (index, &(_, _, wa)) in self.tables.iter().enumerate() {
                kinds[wa][0] = RowKind::Table(index);
            }
            for (index, (_, wa, _, _)) in self.exports.iter().enumerate() {
                kinds[*wa][0] = RowKind::Export(index);
            }
            for (index, (a, j, _)) in self.ch_rows.iter().enumerate() {
                kinds[*a][*j] = RowKind::Challenge(index);
            }
            kinds
        })
    }

    /// Matrix `mat` of template row `j` of array `a` as the prover reads it:
    /// the terms of [`Self::symbolic_rows`] with their factors, borrowed.
    fn sym_lin(&self, a: usize, j: usize, mat: usize) -> Vec<(TermView<'_, F>, Factor)> {
        (0..self.sym_len(a, j, mat))
            .map(|t| self.sym_term(a, j, mat, t))
            .collect()
    }

    /// The number of terms of [`Self::sym_lin`].
    fn sym_len(&self, a: usize, j: usize, mat: usize) -> usize {
        let tuple_len = |tuple: &[Lin<F>]| 1 + tuple.iter().map(Vec::len).sum::<usize>();
        match (self.symbolic()[a][j], mat) {
            (RowKind::Plain, _) => self.template_len(a, j, mat),
            (RowKind::Challenge(index), _) => self.ch_rows[index].2[mat].len(),
            (RowKind::Lookup(lj, _), 1) => self.lookup_row_len(a, lj),
            (RowKind::Table(index), 1) => 1 + self.arrays[self.tables[index].0].cells(),
            (RowKind::Export(index), 1) => tuple_len(&self.exports[index].3),
            _ => 1,
        }
    }

    /// Term `t` of [`Self::sym_lin`] and its factor, without resolving the
    /// rest of the row.
    fn sym_term(&self, a: usize, j: usize, mat: usize, t: usize) -> (TermView<'_, F>, Factor) {
        let one = TermView::ones(SrcView::One);
        match self.symbolic()[a][j] {
            RowKind::Plain => (self.template_term(a, j, mat, t), Factor::One),
            RowKind::Challenge(index) => {
                let (term, f) = &self.ch_rows[index].2[mat][t];
                (TermView::of(term), *f)
            }
            RowKind::Lookup(lj, first_cell) => {
                match mat {
                    0 => (TermView::ones(SrcView::Own(first_cell + lj)), Factor::One),
                    1 => self.lookup_row_term(a, lj, t),
                    _ => {
                        // A copy read that is off has right-hand side 0 there:
                        // per r, or from its mask column.
                        let rhs = match (
                            self.lookup_mask.get(&(a, lj)),
                            self.lookup_mask_col.get(&(a, lj)),
                        ) {
                            (_, Some(&(x, k))) => TermView::ones(SrcView::Link {
                                array: x,
                                cell: k,
                                map: MapView::Identity,
                            }),
                            (Some(on), None) => TermView {
                                src: SrcView::One,
                                coef: CoefView::Slice(on),
                            },
                            (None, None) => one,
                        };
                        (rhs, Factor::One)
                    }
                }
            }
            // Table and copy-entry rows: `g (alpha - t) = m`.
            RowKind::Table(index) => {
                let (va, tid, _) = self.tables[index];
                match (mat, t) {
                    (0, _) => (TermView::ones(SrcView::Own(1)), Factor::One),
                    (1, 0) => (one, Factor::AlphaMinus(tid as u64 + 1)),
                    (1, _) => (
                        TermView::ones(SrcView::Link {
                            array: va,
                            cell: t - 1,
                            map: MapView::Identity,
                        }),
                        Factor::NegBeta(t),
                    ),
                    _ => (TermView::ones(SrcView::Own(0)), Factor::One),
                }
            }
            RowKind::Export(index) => {
                let (_, _, tid, tuple) = &self.exports[index];
                match mat {
                    0 => (TermView::ones(SrcView::Own(1)), Factor::One),
                    1 => tuple_term(t, *tid, tuple),
                    _ => (TermView::ones(SrcView::Own(0)), Factor::One),
                }
            }
        }
    }

    /// A factor's value under the LogUp challenges `(alpha, beta)`; `None`
    /// for the factor 1.
    fn factor_value(ch: &[F], f: Factor) -> Option<F> {
        match f {
            Factor::One => None,
            Factor::AlphaMinus(c) => Some(ch[0] - F::from(c)),
            Factor::NegBeta(e) => Some(-ch[1].pow_vartime([e as u64])),
        }
    }

    /// The template rows with the LogUp rows filled for challenges
    /// `(alpha, beta)`: each symbolic term's coefficients times its factor,
    /// so the terms line up with [`Self::symbolic_rows`] in every proof.
    fn instantiated_rows(&self, ch: &[F]) -> Vec<Vec<[Lin<F>; 3]>> {
        let value = |f: Factor| match f {
            Factor::One => F::ONE,
            Factor::AlphaMinus(c) => ch[0] - F::from(c),
            Factor::NegBeta(e) => -ch[1].pow_vartime([e as u64]),
        };
        self.symbolic_rows()
            .into_iter()
            .map(|rows| {
                rows.into_iter()
                    .map(|row| {
                        row.map(|lin| {
                            lin.into_iter()
                                .map(|(t, f)| {
                                    let v = value(f);
                                    Term {
                                        src: t.src,
                                        coef: t.coef.iter().map(|c| *c * v).collect(),
                                    }
                                })
                                .collect()
                        })
                    })
                    .collect()
            })
            .collect()
    }

    /// The template rows with the LogUp rows written over their challenge
    /// factors: per lookup `h (alpha - f) = 1`, per table entry
    /// `g (alpha - t) = m`, with `f`, `t` compressing (table id + 1, tuple)
    /// by powers of beta. Coefficients never depend on a challenge, so the
    /// compiled evaluation serves every proof.
    fn symbolic_rows(&self) -> Vec<Vec<[Vec<(Term<F>, Factor)>; 3]>> {
        self.require_builder_templates();
        let plain = |lin: &Lin<F>| -> Vec<(Term<F>, Factor)> {
            lin.iter().map(|t| (t.clone(), Factor::One)).collect()
        };
        let ones = |n: usize| Term {
            src: Src::One,
            coef: vec![F::ONE; n].into(),
        };
        let mut rows: Vec<Vec<[Vec<(Term<F>, Factor)>; 3]>> = self
            .arrays
            .iter()
            .map(|arr| {
                arr.rows
                    .iter()
                    .map(|r| [plain(&r[0]), plain(&r[1]), plain(&r[2])])
                    .collect()
            })
            .collect();
        for &(a, first_cell, first_row) in &self.lookup_arrays {
            let arr = &self.arrays[a];
            let n = 1usize << arr.rho;
            for (j, (tid, tuple)) in arr.lookups.iter().enumerate() {
                let mut b = vec![(ones(n), Factor::AlphaMinus(*tid as u64 + 1))];
                for (k, lin) in tuple.iter().enumerate() {
                    b.extend(lin.iter().map(|t| (t.clone(), Factor::NegBeta(k + 1))));
                }
                // A copy read that is off has right-hand side 0 there: per r,
                // or from its mask column.
                let rhs = match (
                    self.lookup_mask.get(&(a, j)),
                    self.lookup_mask_col.get(&(a, j)),
                ) {
                    (_, Some(&(x, k))) => Term {
                        src: Src::Link {
                            array: x,
                            cell: k,
                            map: (0..n).map(Some).collect(),
                        },
                        coef: vec![F::ONE; n].into(),
                    },
                    (Some(on), None) => Term {
                        src: Src::One,
                        coef: on.clone().into(),
                    },
                    (None, None) => ones(n),
                };
                rows[a][first_row + j] =
                    [plain(&own(first_cell + j, n)), b, vec![(rhs, Factor::One)]];
            }
        }
        for &(va, tid, wa) in &self.tables {
            let n = 1usize << self.arrays[wa].rho;
            let ident: Vec<Option<usize>> = (0..n).map(Some).collect();
            let mut b = vec![(ones(n), Factor::AlphaMinus(tid as u64 + 1))];
            for k in 0..self.arrays[va].cells() {
                b.push((
                    Term {
                        src: Src::Link {
                            array: va,
                            cell: k,
                            map: ident.clone(),
                        },
                        coef: vec![F::ONE; n].into(),
                    },
                    Factor::NegBeta(k + 1),
                ));
            }
            rows[wa][0] = [plain(&own(1, n)), b, plain(&own(0, n))];
        }
        for (_, wa, tid, tuple) in &self.exports {
            let n = 1usize << self.arrays[*wa].rho;
            let mut b = vec![(ones(n), Factor::AlphaMinus(*tid as u64 + 1))];
            for (k, lin) in tuple.iter().enumerate() {
                b.extend(lin.iter().map(|t| (t.clone(), Factor::NegBeta(k + 1))));
            }
            rows[*wa][0] = [plain(&own(1, n)), b, plain(&own(0, n))];
        }
        for (a, j, row) in &self.ch_rows {
            rows[*a][*j] = row.clone();
        }
        rows
    }

    /// Row `j` of array `a` of [`Self::symbolic_rows`], built alone (the
    /// row kinds of [`Self::symbolic`] say which replacement it is), so a
    /// pass over the rows holds one row's terms at a time.
    fn symbolic_row(&self, a: usize, j: usize) -> [Vec<(Term<F>, Factor)>; 3] {
        let plain = |lin: &Lin<F>| -> Vec<(Term<F>, Factor)> {
            lin.iter().map(|t| (t.clone(), Factor::One)).collect()
        };
        let unit = |src, n: usize| Term {
            src,
            coef: vec![F::ONE; n].into(),
        };
        let tuple_row = |n: usize, tid: u32, tuple: &[Lin<F>]| {
            let mut b = vec![(unit(Src::One, n), Factor::AlphaMinus(tid as u64 + 1))];
            for (k, lin) in tuple.iter().enumerate() {
                b.extend(lin.iter().map(|t| (t.clone(), Factor::NegBeta(k + 1))));
            }
            b
        };
        match self.symbolic()[a][j] {
            RowKind::Plain => match self.template_row(a, j) {
                std::borrow::Cow::Borrowed(r) => [plain(&r[0]), plain(&r[1]), plain(&r[2])],
                // A packed row's terms are already this pass's own.
                std::borrow::Cow::Owned(r) => {
                    r.map(|lin| lin.into_iter().map(|t| (t, Factor::One)).collect())
                }
            },
            RowKind::Lookup(lj, first_cell) => {
                let n = 1usize << self.arrays[a].rho;
                let (tid, tuple) = (self.lookup_id(a, lj), self.lookup_tuple(a, lj));
                let rhs = match (
                    self.lookup_mask.get(&(a, lj)),
                    self.lookup_mask_col.get(&(a, lj)),
                ) {
                    (_, Some(&(x, k))) => Term {
                        src: Src::Link {
                            array: x,
                            cell: k,
                            map: (0..n).map(Some).collect(),
                        },
                        coef: vec![F::ONE; n].into(),
                    },
                    (Some(on), None) => Term {
                        src: Src::One,
                        coef: on.clone().into(),
                    },
                    (None, None) => unit(Src::One, n),
                };
                [
                    vec![(unit(Src::Own(first_cell + lj), n), Factor::One)],
                    tuple_row(n, tid, &tuple),
                    vec![(rhs, Factor::One)],
                ]
            }
            RowKind::Table(index) => {
                let (va, tid, wa) = self.tables[index];
                let n = 1usize << self.arrays[wa].rho;
                let ident: Vec<Option<usize>> = (0..n).map(Some).collect();
                let mut b = vec![(unit(Src::One, n), Factor::AlphaMinus(tid as u64 + 1))];
                for k in 0..self.arrays[va].cells() {
                    b.push((
                        Term {
                            src: Src::Link {
                                array: va,
                                cell: k,
                                map: ident.clone(),
                            },
                            coef: vec![F::ONE; n].into(),
                        },
                        Factor::NegBeta(k + 1),
                    ));
                }
                [
                    vec![(unit(Src::Own(1), n), Factor::One)],
                    b,
                    vec![(unit(Src::Own(0), n), Factor::One)],
                ]
            }
            RowKind::Export(index) => {
                let (_, wa, tid, tuple) = &self.exports[index];
                let n = 1usize << self.arrays[*wa].rho;
                [
                    vec![(unit(Src::Own(1), n), Factor::One)],
                    tuple_row(n, *tid, tuple),
                    vec![(unit(Src::Own(0), n), Factor::One)],
                ]
            }
            RowKind::Challenge(index) => self.ch_rows[index].2.clone(),
        }
    }

    /// A linear combination's value at instance `i` of array `a`, from `w`.
    fn eval_w<W: Cells<F> + ?Sized>(&self, w: &W, a: usize, lin: &Lin<F>, i: usize) -> F {
        let r = i & ((1 << self.arrays[a].rho) - 1);
        lin.iter()
            .map(|t| match &t.src {
                Src::One => t.coef[r],
                _ => self
                    .ypos(a, &t.src, i)
                    .map_or(F::ZERO, |y| t.coef[r] * w.cell(y)),
            })
            .sum()
    }

    fn helper_batch_capacity(&self) -> usize {
        let present = self
            .lookup_arrays
            .iter()
            .map(|(a, _, _)| self.instances(*a) as u128 * self.template_lookups(*a) as u128)
            .sum::<u128>()
            + self
                .tables
                .iter()
                .map(|(va, _, _)| self.instances(*va) as u128)
                .sum::<u128>()
            + self
                .exports
                .iter()
                .map(|(_, wa, _, _)| self.instances(*wa) as u128)
                .sum::<u128>();
        present.min(MAX_HELPER_BATCH as u128) as usize
    }

    /// The prover's LogUp helpers: `h = 1/(alpha - f)`, `g = m/(alpha - t)`.
    fn fill_helpers<W: Cells<F> + ?Sized>(&self, ch: &[F], w: &mut W) {
        let (alpha, beta) = (ch[0], ch[1]);
        // Every tuple and multiplicity reads first-phase cells. A completed
        // batch can publish its second-phase cells before we visit the rest.
        let mut slots = zeroize::Zeroizing::new(Vec::with_capacity(self.helper_batch_capacity()));
        let mut add = |index, denominator, numerator, witness: &mut W| {
            slots.push(HelperSlot {
                index,
                denominator,
                numerator,
                prefix: F::ZERO,
            });
            if slots.len() == MAX_HELPER_BATCH {
                write_helper_batch(&mut slots, witness);
            }
        };
        // Every instance uses the same public tuple widths and challenge powers.
        // Resolve mask locations and table tags once per lookup.
        let max_arity = self
            .lookup_arrays
            .iter()
            .flat_map(|&(a, _, _)| {
                (0..self.template_lookups(a)).map(move |lj| self.lookup_width(a, lj))
            })
            .chain(self.tables.iter().map(|&(a, _, _)| self.arrays[a].cells()))
            .chain(self.exports.iter().map(|(_, _, _, tuple)| tuple.len()))
            .max()
            .unwrap_or(0);
        let powers: Vec<_> = std::iter::successors(Some(beta), |last| Some(*last * beta))
            .take(max_arity)
            .collect();
        for &(a, first_cell, _) in &self.lookup_arrays {
            let arr = &self.arrays[a];
            let rmask = (1usize << arr.rho) - 1;
            let lookups: Vec<_> = (0..self.template_lookups(a))
                .map(|j| {
                    let block = self
                        .lookup_mask_col
                        .get(&(a, j))
                        .map(|&(x, k)| &self.blocks[x][k]);
                    let mask = self.lookup_mask.get(&(a, j));
                    (
                        alpha - F::from(u64::from(self.lookup_id(a, j)) + 1),
                        (j, self.lookup_width(a, j)),
                        block,
                        mask,
                        &self.blocks[a][first_cell + j],
                    )
                })
                .collect();
            for i in (0..1usize << self.m(a)).filter(|i| self.present(a, *i)) {
                for (tag, (j, width), block, mask, target) in &lookups {
                    let denominator = (0..*width).zip(&powers).fold(*tag, |d, (k, power)| {
                        d - *power * self.lookup_value(w, a, *j, k, i)
                    });
                    let rhs = match *block {
                        Some(block) => w.cell(block.index(i)),
                        None => mask.map_or(F::ONE, |on| on[i & rmask]),
                    };
                    add(target.index(i), denominator, rhs, w);
                }
            }
        }
        for &(va, tid, wa) in &self.tables {
            let tag = alpha - F::from(u64::from(tid) + 1);
            let values = &self.blocks[va][..self.arrays[va].cells()];
            for i in (0..1usize << self.m(va)).filter(|i| self.present(va, *i)) {
                let denominator = values
                    .iter()
                    .zip(&powers)
                    .fold(tag, |d, (block, power)| d - *power * w.cell(block.index(i)));
                add(
                    self.blocks[wa][1].index(i),
                    denominator,
                    w.cell(self.blocks[wa][0].index(i)),
                    w,
                );
            }
        }
        for (_, wa, tid, tuple) in &self.exports {
            let tag = alpha - F::from(u64::from(*tid) + 1);
            for i in (0..1usize << self.m(*wa)).filter(|i| self.present(*wa, *i)) {
                let denominator = tuple.iter().zip(&powers).fold(tag, |d, (lin, power)| {
                    d - *power * self.eval_w(w, *wa, lin, i)
                });
                add(
                    self.blocks[*wa][1].index(i),
                    denominator,
                    w.cell(self.blocks[*wa][0].index(i)),
                    w,
                );
            }
        }
        write_helper_batch(&mut slots, w);
    }

    /// The flat plan of `M(r_x, .)`: per placed block and target r', the
    /// present constraint rows that read it, with their coefficients (public
    /// structure, built on first use).
    fn build_m_blocks(&self, rd: &Readers) -> Vec<MBlock> {
        {
            let mut blocks = Vec::new();
            for (a2, arr2) in self.arrays.iter().enumerate() {
                for k2 in (0..arr2.cells()).filter(|k| self.moved[a2][*k].is_none()) {
                    let list = &rd.readers[a2][k2];
                    let reads: usize = list
                        .iter()
                        .map(|r| {
                            let (a, j, mat, t) = r.at();
                            let n = 1usize << self.arrays[a].rho;
                            match self.sym_term(a, j, mat, t).0.src {
                                SrcView::Link { map, .. } => map.len(n),
                                _ => n,
                            }
                        })
                        .sum();
                    blocks.push(MBlock {
                        a2,
                        k2,
                        bytes: MPlan::<F>::bound(1usize << arr2.rho, reads, list.len()),
                    });
                }
            }
            blocks
        }
    }

    /// [`Self::build_m_blocks`] retained with the circuit (measurement).
    #[cfg(test)]
    fn m_plans(&self) -> &Vec<MBlock> {
        self.m_plans
            .get_or_init(|| self.build_m_blocks(self.readers()))
    }

    /// The flat plan of placed block `(a2, k2)` of `M(r_x, .)`: per target
    /// r', the present constraint rows that read it, a reader's rows
    /// together, with their coefficients (public structure).
    fn m_plan(&self, rd: &Readers, a2: usize, k2: usize) -> MPlan<'_, F> {
        let arr2 = &self.arrays[a2];
        let list = &rd.readers[a2][k2];
        assert!(
            list.len() <= u32::MAX as usize,
            "{}: readers of one block",
            arr2.name
        );
        let terms: Vec<TermView<'_, F>> = list
            .iter()
            .map(|r| {
                let (a, j, mat, t) = r.at();
                self.sym_term(a, j, mat, t).0
            })
            .collect();
        let n2 = 1usize << arr2.rho;
        // Reader `ri`'s reads (target r', source r), r ascending.
        let reads = |ri: usize, f: &mut dyn FnMut(usize, usize)| {
            let n = 1usize << self.arrays[list[ri].at().0].rho;
            match terms[ri].src {
                SrcView::Own(_) => (0..n).for_each(|r| f(r, r)),
                SrcView::Link { map, .. } => {
                    for r in 0..map.len(n) {
                        if let Some(rr) = map.at(r) {
                            assert!(rr < n2, "target instance in block");
                            f(rr, r);
                        }
                    }
                }
                _ => unreachable!("a block's readers own or link it"),
            }
        };
        // A read is an entry when its row is present and its coefficient
        // nonzero.
        let entry = |ri: usize, r: usize| -> Option<F> {
            if !self.r_present(list[ri].at().0, r) {
                return None;
            }
            let coef = terms[ri].coef.at(r);
            (!bool::from(coef.is_zero())).then_some(coef)
        };
        // Count the entries per target, then place them: readers in order,
        // each reader's rows in ascending order within a target.
        let mut offsets = vec![0u32; n2 + 1];
        for ri in 0..list.len() {
            reads(ri, &mut |rr, r| {
                if entry(ri, r).is_some() {
                    offsets[rr + 1] = offsets[rr + 1]
                        .checked_add(1)
                        .expect("reads per target block");
                }
            });
        }
        for r2 in 0..n2 {
            offsets[r2 + 1] = offsets[r2 + 1]
                .checked_add(offsets[r2])
                .expect("total reads per target block");
        }
        let mut entries = vec![MEntry::default(); offsets[n2] as usize];
        for ri in 0..list.len() {
            reads(ri, &mut |rr, r| {
                let Some(coef) = entry(ri, r) else {
                    return;
                };
                let kind = if coef == F::ONE {
                    MCoef::Add
                } else if coef == -F::ONE {
                    MCoef::Subtract
                } else {
                    MCoef::Multiply
                };
                entries[offsets[rr] as usize] = MEntry {
                    reader: ri as u32,
                    r: u32::try_from(r).expect("a constraint row"),
                    kind,
                };
                offsets[rr] += 1;
            });
        }
        // Each cursor now names the end of its target's entries.
        offsets.copy_within(..n2, 1);
        offsets[0] = 0;
        let readers = list
            .iter()
            .zip(terms)
            .map(|(&r, term)| {
                let (a, j, _, _) = r.at();
                let family = self.arrays[a].family;
                MReader {
                    term: r,
                    base: self.row_base[a][j],
                    coef: term.coef,
                    rho: self.arrays[a].rho,
                    all_p: (family != arr2.family).then(|| self.counts[family]),
                }
            })
            .collect();
        MPlan {
            a2,
            k2,
            offsets,
            entries,
            readers,
        }
    }

    /// Template readers of every cell block, constant terms and sum terms
    /// (the prover's gather of `M(r_x, .)`), from the rows as the prover
    /// reads them.
    fn build_readers(&self) -> Readers {
        {
            let mut readers: Vec<Vec<Vec<Reader>>> = self
                .arrays
                .iter()
                .map(|arr| (0..arr.cells()).map(|_| Vec::new()).collect())
                .collect();
            let mut one_readers = Vec::new();
            let mut all_readers: Vec<Vec<Vec<Reader>>> = self
                .arrays
                .iter()
                .map(|arr| vec![Vec::new(); arr.cells()])
                .collect();
            for (a, arr) in self.arrays.iter().enumerate() {
                for j in 0..self.template_rows(a) {
                    for mat in 0..3 {
                        for t in 0..self.sym_len(a, j, mat) {
                            let reader = Reader::new(a, j, mat, t);
                            match self.sym_term(a, j, mat, t).0.src {
                                SrcView::One => one_readers.push(reader),
                                SrcView::Own(k) => readers[a][k].push(reader),
                                SrcView::Link { array, cell, .. } => {
                                    let tf = self.arrays[array].family;
                                    assert!(
                                        tf == arr.family || self.pi[tf] == 0,
                                        "links stay inside a family or read a global array"
                                    );
                                    readers[array][cell].push(reader);
                                }
                                SrcView::All { array, cell } => {
                                    all_readers[array][cell].push(reader)
                                }
                            }
                        }
                    }
                }
            }
            Readers {
                readers,
                one_readers,
                all_readers,
            }
        }
    }

    /// [`Self::build_readers`] retained with the circuit (measurement).
    #[cfg(test)]
    fn readers(&self) -> &Readers {
        self.readers.get_or_init(|| self.build_readers())
    }

    /// Zero a row's absent instances in its owned public coefficient buffer.
    fn masked(&self, mut term: Term<F>, a: usize) -> Term<F> {
        // A shared buffer is copied only when an absent r has a nonzero
        // coefficient: zeroing the others changes no value.
        let stale = |(r, c): (usize, &F)| !self.r_present(a, r) && !c.is_zero_vartime();
        if !matches!(term.src, Src::All { .. }) && term.coef.iter().enumerate().any(stale) {
            for (r, coefficient) in term.coef.iter_mut().enumerate() {
                if !self.r_present(a, r) {
                    *coefficient = F::ZERO;
                }
            }
        }
        term
    }

    /// A term as structured pieces: itself when its coefficients are
    /// constant, geometric or split into slot x step fields; otherwise its
    /// most common coefficient on the active r plus the remainder (e.g. a
    /// constant with corrections at step 0).
    fn pieces(&self, term: Term<F>, a: usize) -> (Term<F>, Option<Term<F>>) {
        let arr = &self.arrays[a];
        let rho = arr.rho;
        let (map, rho_t): (Option<&Vec<Option<usize>>>, usize) = match &term.src {
            Src::One => (None, 0),
            Src::Own(_) => (None, rho),
            Src::Link { array, map, .. } => (Some(map), self.arrays[*array].rho),
            Src::All { .. } => return (term, None),
        };
        let one = matches!(term.src, Src::One);
        let map_at = |r: usize| -> Option<usize> {
            if one {
                Some(0)
            } else {
                map.map_or(Some(r), |mp| mp[r])
            }
        };
        if rho == 0 {
            return (term, None);
        }
        let active =
            (0..1usize << rho).filter(|r| map_at(*r).is_some() && !term.coef[*r].is_zero_vartime());
        let mut rest = active.clone();
        let Some(first) = rest.next() else {
            return (term, None);
        };
        if rest.all(|r| same_public(term.coef[r], term.coef[first])) {
            return (term, None);
        }
        let active: Vec<_> = active.collect();
        if coef_pattern(&term.coef, &active).is_some() {
            return (term, None);
        }
        if split_term(rho, rho_t, &active, &term.coef, &map_at).is_some() {
            return (term, None);
        }
        // The most common coefficient, the first seen on a tie (the compiled
        // program is the same on every build).
        let mut freq: Vec<(usize, F)> = Vec::new();
        for &r in &active {
            match freq.iter_mut().find(|(_, c)| same_public(*c, term.coef[r])) {
                Some(e) => e.0 += 1,
                None => freq.push((1, term.coef[r])),
            }
        }
        let (count, mode) = freq
            .iter()
            .copied()
            .fold((0, F::ZERO), |best, e| if e.0 > best.0 { e } else { best });
        if count < 2 {
            return (term, None);
        }
        let mut base = term.clone();
        let mut rest = term;
        base.coef.fill(F::ZERO);
        for r in active {
            base.coef[r] = mode;
            rest.coef[r] -= mode;
        }
        let nonzero = rest.coef.iter().any(|c| !c.is_zero_vartime());
        (base, nonzero.then_some(rest))
    }

    /// The compiled matrix evaluation: a built circuit's own, compiled on
    /// first use, or an installed program's tape, restored first if it is
    /// out of memory.
    ///
    /// A restore can be refused (no memory, or stored instructions that no
    /// longer give the installed ones). The engine restores the tapes it
    /// let go through [`Self::mount_program`], which reports the refusal;
    /// here, where a caller is already evaluating, a refused restore stops
    /// that evaluation with the same reason rather than run anything else.
    fn plan(&self) -> PlanRef<'_, F> {
        match &self.mounted {
            Some(mounted) => PlanRef::Mounted(
                mounted
                    .try_tape()
                    .unwrap_or_else(|refused| panic!("{}: {}", self.label, refused.reason())),
            ),
            None => PlanRef::Own(self.plan.get_or_init(|| self.compile(None))),
        }
    }

    /// The compiled matrix evaluation if it is in memory now.
    fn resident_plan(&self) -> Option<PlanRef<'_, F>> {
        match &self.mounted {
            Some(mounted) => mounted.resident().map(PlanRef::Mounted),
            None => self.plan.get().map(PlanRef::Own),
        }
    }

    /// The compiled matrix evaluation of a circuit that has one: an
    /// installed program always does, a built circuit once compiled.
    fn compiled_plan(&self) -> Option<PlanRef<'_, F>> {
        match &self.mounted {
            Some(_) => Some(self.plan()),
            None => self.plan.get().map(PlanRef::Own),
        }
    }

    /// Lets an installed program's tape leave memory until it is next
    /// evaluated ([`mounted_tape`]). A built circuit has nothing to drop.
    pub(crate) fn unmount_program(&self) {
        if let Some(mounted) = &self.mounted {
            mounted.unmount();
        }
    }

    /// Restores an installed program's tape now rather than at its next
    /// evaluation, or says why it cannot be restored (it stays out, and a
    /// later call tries again).
    pub(crate) fn mount_program(&self) -> Result<(), mounted_tape::Restore> {
        match &self.mounted {
            Some(mounted) => mounted.try_tape().map(|_| ()),
            None => Ok(()),
        }
    }

    /// Damage an installed program's stored instructions
    /// ([`mounted_tape::Mounted::damage_stored`]).
    #[cfg(test)]
    pub(crate) fn damage_stored_program(&mut self, what: usize) -> bool {
        self.mounted
            .as_mut()
            .is_some_and(|mounted| mounted.damage_stored(what))
    }

    /// Have an installed program's restores refused
    /// ([`mounted_tape::Mounted::refuse_restores`]).
    #[cfg(test)]
    pub(crate) fn refuse_program_restores(&self, how: usize) {
        if let Some(mounted) = &self.mounted {
            mounted.refuse_restores(how);
        }
    }

    /// Whether an installed program's tape is in memory, the bytes of its
    /// stored form, and how often it was restored (measurement and tests).
    pub(crate) fn mounted_program(&self) -> Option<(bool, usize, usize)> {
        self.mounted.as_ref().map(|mounted| {
            let (stored, restored) = mounted.stored_bytes();
            (mounted.resident().is_some(), stored, restored)
        })
    }

    /// Exact program identity for authenticated parameter distribution. Hashes
    /// the complete compiled A/B/C evaluation program, fixed (non-wallet) rows,
    /// phase layout and verifier IO ABI. No witness value or sampled evaluation
    /// substitutes for a program instruction.
    /// The digest's words other than the matrix program, readable (a
    /// mismatch report).
    pub fn digest_summary(&self) -> String {
        let mut h = blake3::Hasher::new();
        self.fixed_values.hash_into(&mut h);
        format!(
            "sx {} rows {} cols {} k {} io {} constraints {} p1 {} pl {} p2 {} fixed {} wallet {} {:?} challenges {} degrees {:?} fixed values {} late {:?} link {:?}",
            self.shape.sx,
            self.shape.row_bits,
            self.shape.col_bits,
            self.shape.k,
            self.io_len,
            self.constraints,
            self.p1_rows,
            self.pl_rows,
            self.p2_rows,
            self.fixed_rows,
            self.wallet_rows,
            self.wallet_io,
            self.phase2_challenges(),
            self.challenge_degrees(),
            h.finalize().to_hex(),
            self.late_io,
            self.link_io
        )
    }

    pub fn program_digest(&self) -> [u8; 32] {
        self.program_digest_with_domain(b"kagemusha-spartan/program/full-logup/v1\0")
    }

    fn program_digest_with_domain(&self, domain: &[u8]) -> [u8; 32] {
        let mut h = blake3::Hasher::new();
        h.update(domain);
        let word = |h: &mut blake3::Hasher, v: usize| {
            h.update(&(v as u64).to_le_bytes());
        };
        word(&mut h, self.shape.label.len());
        h.update(self.shape.label.as_bytes());
        for v in [
            self.shape.sx,
            self.shape.row_bits,
            self.shape.col_bits,
            self.shape.k,
            self.io_len,
            self.constraints,
            self.p1_rows,
            self.pl_rows,
            self.p2_rows,
            self.fixed_rows,
            self.wallet_rows,
            self.wallet_io.unwrap_or(u32::MAX as usize),
        ] {
            word(&mut h, v);
        }
        let degree = self.challenge_degrees();
        for v in [self.phase2_challenges(), degree.0, degree.1] {
            word(&mut h, v);
        }
        // A program not compiled yet is hashed from its builder and dropped:
        // a private circuit's prover never runs it (its folded M(r_x, .)
        // table gives the matrix value), so neither the program nor its
        // register form is built.
        match self.compiled_plan() {
            Some(tape) => hash_tape(
                &mut h,
                tape.inputs,
                tape.regs.ops.len(),
                &tape.pool,
                tape.slot_instructions(),
                tape.out,
            ),
            None => {
                let trace = crate::prof::MemTrace::start();
                let (builder, out) = self.compile_program(None);
                if let Some(trace) = &trace {
                    trace.mark("compile");
                }
                builder.hash_into(&mut h, out);
                if let Some(trace) = trace {
                    trace.mark("hash");
                    println!(
                        "{}; instructions before dead-code removal {}, constants {}",
                        trace.finish(&format!("{} matrix program digest", self.label)),
                        builder.ops.len(),
                        builder.pool.len()
                    );
                }
            }
        }
        // The wallet's omitted row is instance-owned and issuer-certified.
        // fixed_values contains only the trusted global tail.
        word(&mut h, self.fixed_values.len());
        self.fixed_values.hash_into(&mut h);
        word(&mut h, self.late_io.len());
        for &(io, a, c, i) in &self.late_io {
            for v in [io, a, c, i] {
                word(&mut h, v);
            }
        }
        word(&mut h, self.link_io.len());
        for &(a, io) in &self.link_io {
            word(&mut h, a);
            word(&mut h, io);
        }
        *h.finalize().as_bytes()
    }

    /// The compiled matrix evaluation's products of two slots, products by
    /// a constant, and instructions.
    pub fn plan_stats(&self) -> (usize, usize, usize) {
        let p = self.plan();
        (p.muls, p.scales, p.regs.ops.len())
    }

    /// The compiled matrix evaluation's products by a constant whose
    /// canonical value or negation is below 2^16, 2^32 and 2^64, is another
    /// power of two, or is none of these; then its additions, subtractions,
    /// constant loads and squares (the native q benchmark's profile).
    #[cfg(test)]
    pub(crate) fn plan_op_profile(&self) -> ([usize; 5], [usize; 4]) {
        let p = self.plan();
        let class = |c: F| -> usize {
            let words = |v: F| -> [u64; 4] {
                let r = v.to_repr();
                std::array::from_fn(|i| u64::from_le_bytes(r[8 * i..8 * i + 8].try_into().unwrap()))
            };
            let small = |w: [u64; 4], bits: u32| {
                w[1..].iter().all(|x| *x == 0) && (bits == 64 || w[0] >> bits == 0)
            };
            let (a, b) = (words(c), words(-c));
            for (i, bits) in [16, 32, 64].into_iter().enumerate() {
                if small(a, bits) || small(b, bits) {
                    return i;
                }
            }
            let ones = |w: [u64; 4]| w.iter().map(|x| x.count_ones()).sum::<u32>();
            if ones(a) == 1 || ones(b) == 1 { 3 } else { 4 }
        };
        let (mut scales, mut rest) = ([0; 5], [0; 4]);
        for (op, _) in p.regs.ops.iter() {
            match op {
                Op::Scale(_, k) => scales[class(p.pool[k as usize])] += 1,
                Op::Add(..) => rest[0] += 1,
                Op::Sub(..) => rest[1] += 1,
                Op::Const(_) => rest[2] += 1,
                Op::Mul(a, b) if a == b => rest[3] += 1,
                Op::Mul(..) => {}
            }
        }
        (scales, rest)
    }

    /// Equivalent cheaper forms in the compiled matrix evaluation's
    /// canonical instructions (the native q benchmark's profile): products
    /// with a constant-load operand, scales of a single-use scale, sums or
    /// differences of two single-use scales by one constant, scales by one
    /// or minus one, and products with a single-use scale operand.
    #[cfg(test)]
    pub(crate) fn plan_rewrite_profile(&self) -> [usize; 5] {
        let p = self.plan();
        let ops: Vec<Op> = p.slot_instructions().collect();
        let ni = p.inputs;
        let mut uses = vec![0u32; ni + ops.len()];
        for op in &ops {
            let (src, k) = operands(*op);
            for s in &src[..k] {
                uses[*s as usize] += 1;
            }
        }
        for o in p.out {
            uses[o as usize] += 1;
        }
        let at = |s: Slot| (s as usize).checked_sub(ni).map(|i| ops[i]);
        let single_scale = |s: Slot| match at(s) {
            Some(Op::Scale(_, k)) if uses[s as usize] == 1 => Some(k),
            _ => None,
        };
        let mut out = [0usize; 5];
        for op in &ops {
            match *op {
                Op::Mul(a, b) => {
                    if matches!(at(a), Some(Op::Const(_))) || matches!(at(b), Some(Op::Const(_))) {
                        out[0] += 1;
                    }
                    if single_scale(a).is_some() || single_scale(b).is_some() {
                        out[4] += 1;
                    }
                }
                Op::Scale(a, k) => {
                    if single_scale(a).is_some() {
                        out[1] += 1;
                    }
                    let c = p.pool[k as usize];
                    if c == F::ONE || c == -F::ONE {
                        out[3] += 1;
                    }
                }
                Op::Add(a, b) | Op::Sub(a, b) => {
                    if let (Some(x), Some(y)) = (single_scale(a), single_scale(b))
                        && p.pool[x as usize] == p.pool[y as usize]
                    {
                        out[2] += 1;
                    }
                }
                Op::Const(_) => {}
            }
        }
        out
    }

    /// One array's part of `A~, B~, C~` (its own compiled program).
    #[cfg(test)]
    pub fn evals_of(&self, a: usize, rx: &[F], ry: &[F], ch: &[F]) -> (F, F, F) {
        let k = if self.logup() { 2 } else { 0 };
        let inputs: Vec<F> = rx.iter().chain(ry).chain(&ch[..k]).copied().collect();
        self.compile(Some(a)).run(&inputs)
    }

    /// `A~, B~, C~` at `(r_x, r_y)` under the LogUp challenges `ch`: one pass
    /// over the compiled program.
    pub fn evals(&self, rx: &[F], ry: &[F], ch: &[F]) -> (F, F, F) {
        let k = if self.logup() { 2 } else { 0 };
        let inputs: Vec<F> = rx.iter().chain(ry).chain(&ch[..k]).copied().collect();
        self.plan().run(&inputs)
    }

    /// `evals` at many points `(ch, r_x, r_y)`: the compiled program over
    /// groups of lanes, in parallel (native q's evaluations).
    pub fn evals_many(&self, points: &[(&[F], &[F], &[F])]) -> Vec<(F, F, F)> {
        self.plan().run_many(&self.batch_inputs(points))
    }

    /// Native Pasta evaluator for the installed operation programs.
    pub(crate) fn evals_many_pasta(&self, points: &[(&[F], &[F], &[F])]) -> Vec<(F, F, F)>
    where
        F: PastaField,
    {
        let tape = self.plan();
        tape.run_many_with(&self.batch_inputs(points), &tape.pasta_scales())
    }

    fn batch_inputs(&self, points: &[(&[F], &[F], &[F])]) -> Vec<Vec<F>> {
        let k = if self.logup() { 2 } else { 0 };
        points
            .iter()
            .map(|(ch, rx, ry)| rx.iter().chain(*ry).chain(&ch[..k]).copied().collect())
            .collect()
    }

    /// The compiled program's batched form: its registers against its slots.
    pub fn plan_registers(&self) -> (usize, usize) {
        let p = self.plan();
        (p.registers(), p.inputs + p.regs.ops.len())
    }

    /// The fixed witness bits of block `(a2, k2)` against `r_y`, times the
    /// witness half `1 - r_y[0]`, memoized by prefix from the top bit.
    fn fixed_y<'t>(
        &self,
        cache: &mut CompileMap<(usize, usize), V<'t, F>>,
        memo: &mut Memo,
        ry: &[V<'t, F>],
        a2: usize,
        k2: usize,
    ) -> V<'t, F> {
        if let Some(v) = cache.get(&(a2, k2)) {
            return *v;
        }
        let sw = self.shape.sw();
        let block = &self.blocks[a2][k2];
        let fixed = low_bits(sw) & !block.offset(low_bits(self.m(a2)));
        // A block in z's public half (an io array) has selector r_y[0]; the
        // shared prefix memo assumes the witness half, so it uses its own.
        let v = if (block.base >> sw) & 1 == 1 {
            Memo::default().product(fixed, block.base, ry[0], &|b| ry[sw - b])
        } else {
            memo.product(fixed, block.base, ry[0].c(F::ONE) - ry[0], &|b| ry[sw - b])
        };
        cache.insert((a2, k2), v);
        v
    }

    /// Compiles `A~, B~, C~` (all arrays, or one) into a straight-line
    /// program over `(r_x, r_y, alpha, beta)`. A matrix-MLE term factors into
    /// its row's fixed bits, a sum over `r`, and its target block's fixed
    /// bits and `p` sum. Each array multiplies the block factors once per
    /// target block, sums over `r` in closed form where the coefficients
    /// have a pattern, and builds r-bit tables only for the rest; equal
    /// subexpressions share one slot.
    fn compile(&self, only: Option<usize>) -> Tape<F> {
        let (builder, out) = self.compile_program(only);
        builder.finish(out)
    }

    /// [`Self::compile`]'s builder and outputs, before dead code is dropped
    /// (its sharing tables already gone).
    fn compile_program(&self, only: Option<usize>) -> (Builder<F>, [Slot; 3]) {
        let (sx, sw) = (self.shape.sx, self.shape.sw());
        let lookups = self.logup();
        // Diagnostics, read once: the environment never changes the program.
        let trace_terms = std::env::var("ZKS_EVALS_TRACE").is_ok();
        let memory = crate::prof::memory_enabled();
        let cell = RefCell::new(Builder::<F>::new(sx + sw + 1 + if lookups { 2 } else { 0 }));
        let tb = &cell;
        let input = |i: usize| V {
            t: tb,
            s: i as Slot,
        };
        let rx: Vec<V<'_, F>> = (0..sx).map(input).collect();
        let ry: Vec<V<'_, F>> = (0..=sw).map(|i| input(sx + i)).collect();
        let (one, zero) = (V::lift(tb, F::ONE), V::lift(tb, F::ZERO));
        let muls = || tb.borrow().muls;
        let factor_of = |f: Factor| -> V<'_, F> {
            match f {
                Factor::One => one,
                Factor::AlphaMinus(c) => input(sx + sw + 1) - one.c(F::from(c)),
                Factor::NegBeta(e) => {
                    let beta = input(sx + sw + 2);
                    zero - (1..e).fold(beta, |p, _| p * beta)
                }
            }
        };
        // Products per stage: fx, fy, sum sides, sum terms, single r,
        // pattern (closed forms), -, points, split, enumeration, per term,
        // block finals, p sums.
        let mut cat = [0usize; 13];
        let one_eq = ry[1..].iter().fold(ry[0], |p, r| p * (one - *r));
        let mut acc = [zero; 3];
        // Shared by every array: fixed y bits per block, r-bit tables of
        // target positions, fixed-bit products by prefix, single-point y
        // products, p sums and sum-row sides.
        let mut fixed_y: CompileMap<(usize, usize), V<'_, F>> = CompileMap::default();
        let mut ty: CompileMap<Vec<usize>, Vec<V<'_, F>>> = CompileMap::default();
        let mut memo_x = Memo::default();
        let mut memo_y = Memo::default();
        let mut memo_ty = Memo::default();
        let mut psums: CompileMap<(usize, usize, usize, bool, Vec<usize>), V<'_, F>> =
            CompileMap::default();
        let mut sides: CompileMap<(Vec<usize>, usize, (usize, usize, usize)), V<'_, F>> =
            CompileMap::default();
        let mut array_peak = (0usize, 0usize);
        for (a, arr) in self.arrays.iter().enumerate() {
            if only.is_some_and(|o| o != a) {
                continue;
            }
            let (m, rho) = (self.m(a), arr.rho);
            let (pi, n) = (m - rho, 1usize << rho);
            let count = self.counts[arr.family];
            let xs: Vec<V<'_, F>> = (0..rho).map(|t| rx[sx - 1 - t]).collect();
            // Per target block (and per factor for the constant): the sum of
            // fx * s over the array's terms, multiplied by the block's factors
            // once.
            let mut blk: BTreeMap<(usize, usize, usize), V<'_, F>> = BTreeMap::new();
            let mut ones: BTreeMap<(usize, Factor), V<'_, F>> = BTreeMap::new();
            let mut memo_tx = Memo::default();
            // Factors depend on the target's r-bit positions, not its cell:
            // the cells of one array share them.
            let mut factors: CompileMap<FactorKey, V<'_, F>> = CompileMap::default();
            let mut closed: CompileMap<PatternKey, Option<V<'_, F>>> = CompileMap::default();
            let mut tx: Option<Vec<V<'_, F>>> = None;
            let mut tparts: CompileMap<usize, Vec<V<'_, F>>> = CompileMap::default();
            for j in 0..self.template_rows(a) {
                let row = self.symbolic_row(a, j);
                let base = self.row_base[a][j];
                let m0 = muls();
                let fx =
                    memo_x.product(low_bits(sx) & !low_bits(m), base, one, &|b| rx[sx - 1 - b]);
                cat[0] += muls() - m0;
                let mut row_all = [zero; 3];
                // Per (matrix, block, factor, r sum): the sum of the terms'
                // chunk points times their constants (linear, so free in a
                // circuit), multiplied by the row factor and the r sum once.
                let mut grouped: BTreeMap<
                    (usize, usize, usize, Factor, Slot),
                    (V<'_, F>, V<'_, F>),
                > = BTreeMap::new();
                for (mat, lin) in row.into_iter().enumerate() {
                    let pieces = lin.into_iter().flat_map(|(term, factor)| {
                        let (base, rest) = self.pieces(self.masked(term, a), a);
                        std::iter::once(base)
                            .chain(rest)
                            .map(move |piece| (piece, factor))
                    });
                    for (term, fac) in pieces {
                        let (a2, map): (Option<(usize, usize)>, Option<&Vec<Option<usize>>>) =
                            match &term.src {
                                Src::One => (None, None),
                                Src::Own(k) => (Some((a, *k)), None),
                                Src::Link { array, cell, map } => {
                                    (Some((*array, *cell)), Some(map))
                                }
                                Src::All { array, cell } => {
                                    // Sum over every instance of the block: y-only
                                    // prefix sums over its p and r bits.
                                    let m0 = muls();
                                    let fy =
                                        self.fixed_y(&mut fixed_y, &mut memo_y, &ry, *array, *cell);
                                    cat[1] += muls() - m0;
                                    let block = &self.blocks[*array][*cell];
                                    let arr2 = &self.arrays[*array];
                                    let (rho2, pi2) = (arr2.rho, self.m(*array) - arr2.rho);
                                    let wbits: Vec<usize> =
                                        (0..pi2 + rho2).map(|t| block.wbit(t)).collect();
                                    let m0 = muls();
                                    let (s2, inner2, outer2) = self.rfield[*array];
                                    let side = *sides
                                        .entry((
                                            wbits,
                                            self.counts[arr2.family],
                                            self.rfield[*array],
                                        ))
                                        .or_insert_with(|| {
                                            let side = |bits: Vec<usize>, limit: usize| {
                                                let g: Vec<(V<'_, F>, V<'_, F>)> = bits
                                                    .into_iter()
                                                    .map(|b| (one - ry[sw - b], ry[sw - b]))
                                                    .collect();
                                                prefix_sum(&g, limit, one)
                                            };
                                            side(
                                                (0..pi2).map(|u| block.wbit(rho2 + u)).collect(),
                                                self.counts[arr2.family],
                                            ) * side(
                                                (0..s2).map(|t| block.wbit(t)).collect(),
                                                inner2,
                                            ) * side(
                                                (s2..rho2).map(|t| block.wbit(t)).collect(),
                                                outer2,
                                            )
                                        });
                                    cat[2] += muls() - m0;
                                    let m0 = muls();
                                    row_all[mat] =
                                        row_all[mat] + fy * side * factor_of(fac) * term.coef[0];
                                    cat[3] += muls() - m0;
                                    continue;
                                }
                            };
                        // The target block's r bits.
                        let wb: Vec<usize> = a2.map_or(Vec::new(), |(a2, k2)| {
                            (0..self.arrays[a2].rho)
                                .map(|t| self.blocks[a2][k2].wbit(t))
                                .collect()
                        });
                        let ys: Vec<V<'_, F>> = wb.iter().map(|b| ry[sw - b]).collect();
                        let active: Vec<usize> = (0..n)
                            .filter(|r| {
                                map.map_or(true, |mp| mp[*r].is_some())
                                    && !term.coef[*r].is_zero_vartime()
                            })
                            .collect();
                        if active.is_empty() {
                            continue;
                        }
                        // Target bits that every active r shares (a chunk array's
                        // chunk index) are one point product, memoized by prefix
                        // from the top bit; the rest of the term sees the low
                        // bits only, so every chunk shares its closed form.
                        let mut high = one;
                        let mut low_map: Option<Vec<Option<usize>>> = None;
                        let (wb, ys) = match map {
                            Some(mp) => {
                                let t0 = mp[active[0]].unwrap();
                                let diff = active
                                    .iter()
                                    .fold(0usize, |d, r| d | (mp[*r].unwrap() ^ t0));
                                let hy = (usize::BITS - diff.leading_zeros()) as usize;
                                if hy < wb.len() {
                                    let (at, cell) = a2.expect("a mapped term targets a block");
                                    let block = &self.blocks[at][cell];
                                    let mask = low_bits(hy);
                                    let high_bits = low_bits(wb.len()) & !mask;
                                    let positions = block.offset(high_bits);
                                    high = memo_ty.product(
                                        positions,
                                        block.offset(t0 & high_bits),
                                        one,
                                        &|b| ry[sw - b],
                                    );
                                    low_map =
                                        Some(mp.iter().map(|m| m.map(|t| t & mask)).collect());
                                    (wb[..hy].to_vec(), ys[..hy].to_vec())
                                } else {
                                    (wb, ys)
                                }
                            }
                            None => (wb, ys),
                        };
                        let map: Option<&Vec<Option<usize>>> = low_map.as_ref().or(map);
                        let map_at =
                            |r: usize| -> Option<usize> { map.map_or(Some(r), |mp| mp[r]) };
                        let tag = match &term.src {
                            Src::One => 0u8,
                            Src::Own(_) => 1,
                            _ => 2,
                        };
                        let m0 = muls();
                        let full = active.len() > 1;
                        let pattern: Option<(F, V<'_, F>)> = match if full {
                            coef_pattern(&term.coef, &active)
                        } else {
                            None
                        } {
                            None => None,
                            Some((c0, q)) => {
                                // The whole active set: terms with the same
                                // ends but different gaps differ.
                                let key = PatternKey {
                                    tag,
                                    wb: wb.clone(),
                                    map: map.cloned(),
                                    q: q.to_repr(),
                                    active: active.clone(),
                                };
                                let found = *closed.entry(key).or_insert_with(|| {
                                    let target = match (&term.src, map) {
                                        (Src::One, _) => Target::One,
                                        (_, None) => Target::Own(&ys),
                                        (_, Some(mp)) => Target::Link(mp, &ys),
                                    };
                                    let mut unit = vec![F::ZERO; n];
                                    if same_public(q, F::ONE) {
                                        for &r in &active {
                                            unit[r] = F::ONE;
                                        }
                                    } else {
                                        // q^r as a running product over the
                                        // ascending active r.
                                        let (mut at, mut power) = (0, F::ONE);
                                        for &r in &active {
                                            while at < r {
                                                power *= q;
                                                at += 1;
                                            }
                                            unit[r] = power;
                                        }
                                    }
                                    r_closed(rho, n, &unit, &target, &xs, one)
                                });
                                found.map(|f| (c0, f))
                            }
                        };
                        // Few active r: points, unless a slot x step split has
                        // a closed-form step sum (then its factors are cheap).
                        let structured = active.len() == 1 || pattern.is_some();
                        let sp_opt = if structured {
                            None
                        } else {
                            split_term(rho, wb.len(), &active, &term.coef, &|r| {
                                if tag == 0 { Some(0) } else { map_at(r) }
                            })
                        };
                        let step_closed = sp_opt.as_ref().is_some_and(|sp| {
                            let ind: Vec<F> = sp
                                .ls
                                .iter()
                                .map(|l| if l.is_some() { F::ONE } else { F::ZERO })
                                .collect();
                            let target = if tag == 0 {
                                Target::One
                            } else {
                                Target::Link(&sp.ls, &ys[..sp.lo_t.min(ys.len())])
                            };
                            r_closed(sp.lo, 1 << sp.lo, &ind, &target, &xs[..sp.lo], one).is_some()
                        });
                        let use_points = active.len() <= POINTS && !step_closed;
                        let path;
                        // The r sum as a slot times a constant: terms of a row that
                        // share the slot share its product with fx.
                        let (s, sc): (V<'_, F>, F) = if active.len() == 1 || use_points {
                            // E_x(r) and E_y(r') memoized by bit prefix (shared
                            // by every term).
                            path = if active.len() == 1 { 4 } else { 7 };
                            let mut sum = zero;
                            for &r in &active {
                                let ex = memo_tx.product(low_bits(rho), r, one, &|t| xs[t]);
                                let ey = match (map_at(r), a2) {
                                    (Some(rr), Some((at, cell))) => {
                                        let block = &self.blocks[at][cell];
                                        let target_bits = low_bits(wb.len());
                                        let positions = block.offset(target_bits);
                                        memo_ty.product(
                                            positions,
                                            block.offset(rr & target_bits),
                                            one,
                                            &|b| ry[sw - b],
                                        )
                                    }
                                    _ => one,
                                };
                                sum = sum + ex * ey * term.coef[r];
                            }
                            (sum, F::ONE)
                        } else if let Some((c0, factor)) = pattern {
                            path = 5;
                            (factor, c0)
                        } else if let Some(sp) = sp_opt {
                            // Two fields: a slot sum times a step sum.
                            path = 8;
                            let (lo, lo_t) = (sp.lo, sp.lo_t);
                            let (xs_lo, xs_hi) = xs.split_at(lo);
                            let (ys_lo, ys_hi) = ys.split_at(lo_t.min(ys.len()));
                            let (wb_lo, wb_hi) = wb.split_at(lo_t.min(wb.len()));
                            let skey = FactorKey::Step(tag, wb_lo.to_vec(), lo, sp.ls.clone());
                            let step = *factors.entry(skey).or_insert_with(|| {
                                let ind: Vec<F> = sp
                                    .ls
                                    .iter()
                                    .map(|l| if l.is_some() { F::ONE } else { F::ZERO })
                                    .collect();
                                let target = if tag == 0 {
                                    Target::One
                                } else {
                                    Target::Link(&sp.ls, ys_lo)
                                };
                                r_sum(lo, 1 << lo, &ind, &target, xs_lo, one)
                            });
                            let first = sp
                                .hs
                                .iter()
                                .position(|h| h.is_some())
                                .expect("an active slot");
                            let c0 = sp.cs[first];
                            let c0_inv = c0.invert().unwrap();
                            let norm: Vec<F> = sp.cs.iter().map(|c| *c * c0_inv).collect();
                            let nkey: Vec<[u8; 32]> = norm.iter().map(|c| c.to_repr()).collect();
                            let hkey =
                                FactorKey::Slot(tag, wb_hi.to_vec(), lo, sp.hs.clone(), nkey);
                            let slot = match factors.get(&hkey) {
                                Some(f) => *f,
                                None => {
                                    let target = if tag == 0 {
                                        Target::One
                                    } else {
                                        Target::Link(&sp.hs, ys_hi)
                                    };
                                    let f = match r_closed(
                                        rho - lo,
                                        sp.hs.len(),
                                        &norm,
                                        &target,
                                        xs_hi,
                                        one,
                                    ) {
                                        Some(f) => f,
                                        None => {
                                            let txh = tparts
                                                .entry(lo)
                                                .or_insert_with(|| table(xs_hi, one))
                                                .clone();
                                            let tyh = if tag == 0 {
                                                Vec::new()
                                            } else {
                                                ty.entry(wb_hi.to_vec())
                                                    .or_insert_with(|| table(ys_hi, one))
                                                    .clone()
                                            };
                                            (0..sp.hs.len()).filter(|h| sp.hs[*h].is_some()).fold(
                                                zero,
                                                |s, h| {
                                                    let ey = if tag == 0 {
                                                        one
                                                    } else {
                                                        tyh[sp.hs[h].unwrap()]
                                                    };
                                                    s + txh[h] * ey * norm[h]
                                                },
                                            )
                                        }
                                    };
                                    factors.insert(hkey, f);
                                    f
                                }
                            };
                            (slot * step, c0)
                        } else {
                            // No structure: r-bit tables, then one product per active r.
                            path = 9;
                            let txv = tx.get_or_insert_with(|| table(&xs, one)).clone();
                            let tyv: Vec<V<'_, F>> = if a2.is_some() {
                                ty.entry(wb.clone())
                                    .or_insert_with(|| table(&ys, one))
                                    .clone()
                            } else {
                                Vec::new()
                            };
                            let sum = active.iter().fold(zero, |s, &r| {
                                let ey = if a2.is_some() {
                                    tyv[map_at(r).unwrap()]
                                } else {
                                    one
                                };
                                s + txv[r] * ey * term.coef[r]
                            });
                            (sum, F::ONE)
                        };
                        cat[path] += muls() - m0;
                        if trace_terms && (path == 9 || (path == 5 && muls() - m0 > 30)) {
                            let kind = match &term.src {
                                Src::One => "one".to_string(),
                                Src::Own(k) => format!("own {k}"),
                                Src::Link { array, cell, map } => format!(
                                    "link {}:{cell} map {:?}",
                                    self.arrays[*array].name,
                                    &map[..map.len().min(40)]
                                ),
                                Src::All { .. } => "all".to_string(),
                            };
                            let coefs: String = term
                                .coef
                                .iter()
                                .take(40)
                                .map(|c| if bool::from(c.is_zero()) { '0' } else { '1' })
                                .collect();
                            eprintln!(
                                "trace path {path} cost {} array {} row {j} mat {mat}: {kind}; active {} of r_count {}; nonzero coef {coefs}",
                                muls() - m0,
                                arr.name,
                                active.len(),
                                arr.r_count
                            );
                        }
                        let m0 = muls();
                        match a2 {
                            None => {
                                let e = ones.entry((mat, fac)).or_insert(zero);
                                *e = *e + fx * s * high * sc;
                            }
                            Some((a2, k2)) => {
                                let e = grouped.entry((mat, a2, k2, fac, s.s)).or_insert((s, zero));
                                e.1 = e.1 + high * sc;
                            }
                        }
                        cat[10] += muls() - m0;
                    }
                }
                let m0 = muls();
                for (&(mat, a2, k2, fac, _), &(s, sum)) in &grouped {
                    let e = blk.entry((mat, a2, k2)).or_insert(zero);
                    *e = *e + fx * factor_of(fac) * s * sum;
                }
                cat[10] += muls() - m0;
                let m0 = muls();
                for mat in 0..3 {
                    acc[mat] = acc[mat] + fx * row_all[mat];
                }
                cat[3] += muls() - m0;
            }
            if !ones.is_empty() {
                let m0 = muls();
                let g: Vec<(V<'_, F>, V<'_, F>)> = (0..pi)
                    .map(|u| {
                        let x = rx[sx - 1 - (rho + u)];
                        (one - x, x)
                    })
                    .collect();
                let f = one_eq * prefix_sum(&g, count, one);
                for (&(mat, fac), sum) in &ones {
                    acc[mat] = acc[mat] + *sum * (f * factor_of(fac));
                }
                cat[11] += muls() - m0;
            }
            for (&(mat, a2, k2), sum) in &blk {
                let m0 = muls();
                let fy = self.fixed_y(&mut fixed_y, &mut memo_y, &ry, a2, k2);
                cat[1] += muls() - m0;
                let block = &self.blocks[a2][k2];
                let rho2 = self.arrays[a2].rho;
                let global =
                    self.pi[self.arrays[a2].family] == 0 && self.arrays[a2].family != arr.family;
                let pbits: Vec<usize> = if global {
                    Vec::new()
                } else {
                    (0..pi).map(|u| block.wbit(rho2 + u)).collect()
                };
                let m0 = muls();
                let ps = *psums
                    .entry((rho, pi, count, global, pbits))
                    .or_insert_with(|| {
                        let g: Vec<(V<'_, F>, V<'_, F>)> = (0..pi)
                            .map(|u| {
                                let x = rx[sx - 1 - (rho + u)];
                                if global {
                                    (one - x, x)
                                } else {
                                    eq_pair(x, ry[sw - block.wbit(rho2 + u)], one)
                                }
                            })
                            .collect();
                        prefix_sum(&g, count, one)
                    });
                cat[12] += muls() - m0;
                let m0 = muls();
                acc[mat] = acc[mat] + *sum * (fy * ps);
                cat[11] += muls() - m0;
            }
            if memory {
                let keys = closed
                    .keys()
                    .map(|key| key.heap_bytes() + size_of::<(PatternKey, Option<V<'_, F>>)>())
                    .sum::<usize>()
                    + factors
                        .keys()
                        .map(|key| key.heap_bytes() + size_of::<(FactorKey, V<'_, F>)>())
                        .sum::<usize>();
                let memo = memo_tx.heap_bytes();
                array_peak = array_peak.max((keys + memo, a));
            }
        }
        if only.is_none() && std::env::var("ZKS_EVALS_BREAKDOWN").is_ok() {
            eprintln!(
                "evals breakdown (products of two slots before dead-code removal): fx {} fy {} sum-sides {} sum-terms {} single-r {} pattern {} points {} split {} enumerate {} per-term {} block-finals {} p-sums {} = {}",
                cat[0],
                cat[1],
                cat[2],
                cat[3],
                cat[4],
                cat[5],
                cat[7],
                cat[8],
                cat[9],
                cat[10],
                cat[11],
                cat[12],
                muls()
            );
        }
        let out = acc.map(|v| v.s);
        if memory {
            let keyed = |m: &Memo| (m.len(), m.heap_bytes());
            let b = tb.borrow();
            println!(
                "matrix compile tables {}: ops {} shared {} (cap {}) pool {}; memo x {:?} y {:?} ty {:?}; ty {} psums {} sides {} fixed_y {}; largest array tables {} B (array {})",
                self.label,
                b.ops.len(),
                b.shared.len(),
                b.shared.capacity(),
                b.pool.len(),
                keyed(&memo_x),
                keyed(&memo_y),
                keyed(&memo_ty),
                ty.len(),
                psums.len(),
                sides.len(),
                fixed_y.len(),
                array_peak.0,
                array_peak.1
            );
        }
        let mut builder = std::mem::replace(&mut *tb.borrow_mut(), Builder::new(0));
        // Only the instructions and the pool remain needed.
        builder.shared = Default::default();
        builder.pool_index = CompileMap::default();
        builder.const_slot = CompileMap::default();
        (builder, out)
    }

    /// Cells and template rows over all instances.
    pub fn sizes(&self) -> (usize, usize) {
        let mut cells = 0;
        let mut rows = 0;
        for a in 0..self.arrays.len() {
            let n = self.instances(a);
            cells += self.placed_cells(a) * n;
            rows += self.template_rows(a) * n;
        }
        (cells, rows)
    }

    /// Every matrix entry `(matrix, x, y, value)` (tests and the sparse
    /// comparison).
    #[cfg(test)]
    pub fn entries(&self, ch: &[F]) -> Vec<(usize, usize, usize, F)> {
        self.entries_of(ch, None)
    }

    /// The entries of every array, or of one.
    #[cfg(test)]
    pub fn entries_of(&self, ch: &[F], only: Option<usize>) -> Vec<(usize, usize, usize, F)> {
        // Selecting one array must not clone and instantiate every other
        // array. Streaming matrix audits call this once per array; the old
        // implementation made them quadratic in the program size.
        let mut out = Vec::new();
        for (a, arr) in self.arrays.iter().enumerate() {
            if only.is_some_and(|o| o != a) {
                continue;
            }
            let rmask = (1 << arr.rho) - 1;
            for j in 0..self.template_rows(a) {
                for mat in 0..3 {
                    let lin = self.sym_lin(a, j, mat);
                    let factors: Vec<F> = lin
                        .iter()
                        .map(|(_, f)| Self::factor_value(ch, *f).unwrap_or(F::ONE))
                        .collect();
                    for i in (0..1 << self.m(a)).filter(|i| self.present(a, *i)) {
                        for ((term, _), factor) in lin.iter().zip(&factors) {
                            if let SrcView::All { array, cell } = term.src {
                                for i2 in
                                    (0..1 << self.m(array)).filter(|i2| self.present(array, *i2))
                                {
                                    out.push((
                                        mat,
                                        self.row_base[a][j] + i,
                                        self.blocks[array][cell].index(i2),
                                        term.coef.at(0) * factor,
                                    ));
                                }
                            } else if let Some(y) = self.ypos_view(a, term.src, i) {
                                out.push((
                                    mat,
                                    self.row_base[a][j] + i,
                                    y,
                                    term.coef.at(i & rmask) * factor,
                                ));
                            }
                        }
                    }
                }
            }
        }
        out
    }

    /// The same circuit as a sparse assembly (stage A's representation).
    pub fn to_assembly(&self) -> Assembly<F> {
        self.require_builder_templates();
        let mut asm = Assembly::<F>::new();
        // The sparse form runs its own LogUp: no helper cells, helper arrays,
        // sum row or placeholder rows. Copies wire directly (equality rows
        // below), so it has no index columns or entry arrays either.
        let helper_arrays: Vec<usize> = self
            .tables
            .iter()
            .map(|t| t.2)
            .chain(self.exports.iter().map(|e| e.1))
            .chain(self.index_arrays.iter().map(|x| x.1))
            .chain(self.arrays.iter().position(|a| a.name == "lookup sum"))
            .collect();
        let first_helper = |a: usize| {
            self.lookup_arrays
                .iter()
                .find(|l| l.0 == a)
                .map(|l| (l.1, l.2))
        };
        let mut var: Vec<Vec<Vec<u32>>> = Vec::new();
        for (a, arr) in self.arrays.iter().enumerate() {
            let keep = |k: usize| {
                !helper_arrays.contains(&a)
                    && first_helper(a).is_none_or(|(fc, _)| k < fc)
                    && self.moved[a][k].is_none()
            };
            var.push(
                arr.values
                    .iter()
                    .enumerate()
                    .map(|(k, vals)| {
                        (0..1 << self.m(a))
                            .map(|i| {
                                if self.present(a, i) && keep(k) {
                                    asm.var(vals[i], arr.widths[k])
                                } else {
                                    u32::MAX
                                }
                            })
                            .collect()
                    })
                    .collect(),
            );
        }
        for (a, arr) in self
            .arrays
            .iter()
            .enumerate()
            .filter(|(a, arr)| arr.fixed && !helper_arrays.contains(a))
        {
            for (k, vals) in arr.values.iter().enumerate() {
                for i in (0..1 << self.m(a)).filter(|i| self.present(a, *i)) {
                    asm.row(
                        vec![(var[a][k][i], F::ONE), (0, -vals[i])],
                        vec![(0, F::ONE)],
                        Vec::new(),
                    );
                }
            }
        }
        // A sum term of an ordinary row reads every present instance (the
        // LogUp sum row is not exported: the sparse form runs its own LogUp).
        let lc = |a: usize, i: usize, lin: &Lin<F>| -> SLc<F> {
            let arr = &self.arrays[a];
            let (p, r) = (i >> arr.rho, i & ((1 << arr.rho) - 1));
            lin.iter()
                .flat_map(|t| -> Vec<(u32, F)> {
                    match &t.src {
                        Src::One => vec![(0, t.coef[r])],
                        Src::Own(k) => vec![(var[a][*k][i], t.coef[r])],
                        Src::Link { array, cell, map } => {
                            let pp = if self.global(*array) { 0 } else { p };
                            map[r]
                                .map(|rr| {
                                    (
                                        var[*array][*cell][(pp << self.arrays[*array].rho) | rr],
                                        t.coef[r],
                                    )
                                })
                                .into_iter()
                                .collect()
                        }
                        Src::All { array, cell } => (0..1usize << self.m(*array))
                            .filter(|i2| self.present(*array, *i2))
                            .map(|i2| (var[*array][*cell][i2], t.coef[0]))
                            .collect(),
                    }
                })
                .collect()
        };
        for (a, arr) in self.arrays.iter().enumerate() {
            if helper_arrays.contains(&a) {
                continue;
            }
            let rows = first_helper(a).map_or(arr.rows.len(), |(_, fr)| fr);
            for i in (0..1 << self.m(a)).filter(|i| self.present(a, *i)) {
                for row in &arr.rows[..rows] {
                    asm.row(lc(a, i, &row[0]), lc(a, i, &row[1]), lc(a, i, &row[2]));
                }
            }
        }
        for &(va, tid, _) in &self.tables {
            let entries: Vec<Vec<F>> = (0..1usize << self.m(va))
                .filter(|i| self.present(va, *i))
                .map(|i| self.arrays[va].values.iter().map(|col| col[i]).collect())
                .collect();
            let t = asm.table(&format!("table {tid}"), || entries);
            for &(a, _, _) in &self.lookup_arrays {
                for i in (0..1 << self.m(a)).filter(|i| self.present(a, *i)) {
                    for (lt, tuple) in &self.arrays[a].lookups {
                        if *lt == tid {
                            asm.lookup(t, tuple.iter().map(|lin| lc(a, i, lin)).collect());
                        }
                    }
                }
            }
        }
        // Each copy read equals its entry, value by value.
        for (a, tuple, from) in &self.copy_imports {
            for (i, f) in from.iter().enumerate() {
                let Some((e, j)) = f else { continue };
                if !self.present(*a, i) {
                    continue;
                }
                let (ea, et) = &self.copy_exports[*e];
                for (li, le) in tuple.iter().zip(et) {
                    let mut d = lc(*a, i, li);
                    d.extend(lc(*ea, *j, le).into_iter().map(|(v, c)| (v, -c)));
                    asm.row(d, vec![(0, F::ONE)], Vec::new());
                }
            }
        }
        asm
    }
}

/// `sum_{p < count} prod_u g_u(p_u)` for `g_u = (g_u(0), g_u(1))`, bit `u`
/// of `p` (least significant first): the p range of a family that does not
/// fill its power of two.
fn prefix_sum<'t, F: Scalar>(g: &[(V<'t, F>, V<'t, F>)], count: usize, one: V<'t, F>) -> V<'t, F> {
    if count >= 1 << g.len() {
        return g.iter().fold(one, |p, (a, b)| p * (*a + *b));
    }
    let mut low = vec![one; g.len() + 1];
    for (u, (a, b)) in g.iter().enumerate() {
        low[u + 1] = low[u] * (*a + *b);
    }
    let (mut sum, mut prefix) = (one.c(F::ZERO), one);
    for u in (0..g.len()).rev() {
        if (count >> u) & 1 == 1 {
            sum = sum + prefix * g[u].0 * low[u];
            prefix = prefix * g[u].1;
        } else {
            prefix = prefix * g[u].0;
        }
    }
    sum
}

/// `((1 - x)(1 - y), x y)`: one product.
fn eq_pair<'t, F: Scalar>(x: V<'t, F>, y: V<'t, F>, one: V<'t, F>) -> (V<'t, F>, V<'t, F>) {
    let xy = x * y;
    (one - x - y + xy, xy)
}

/// `prod_t eq(bits[t], bit t of r)`.
fn e_at<'t, F: Scalar>(bits: &[V<'t, F>], r: usize, one: V<'t, F>) -> V<'t, F> {
    bits.iter().enumerate().fold(one, |p, (t, x)| {
        let hi = p * *x;
        if (r >> t) & 1 == 1 { hi } else { p - hi }
    })
}

/// `E(r)` for every `r` (bit `t` of `r` against `bits[t]`), one product per
/// entry.
fn table<'t, F: Scalar>(bits: &[V<'t, F>], one: V<'t, F>) -> Vec<V<'t, F>> {
    let mut tab = vec![one];
    for (t, b) in bits.iter().enumerate() {
        let mut next = vec![one; tab.len() * 2];
        for (r, v) in tab.iter().enumerate() {
            let high = *v * *b;
            next[r] = *v - high;
            next[r | (1 << t)] = high;
        }
        tab = next;
    }
    tab
}

/// Terms with at most this many active r are summed point by point.
const POINTS: usize = 8;

/// A mask of the lowest `width` bit positions, including a full machine word.
fn low_bits(width: usize) -> usize {
    !usize::MAX.checked_shl(width as u32).unwrap_or(0)
}

/// Prefix products for one set of variables and one root. Within each set
/// of bit positions, the one bits identify a product. Keeping the positions
/// once per table lets each entry store only its one bits and its slot.
#[derive(Default)]
struct Memo {
    levels: CompileMap<usize, CompileMap<usize, Slot>>,
}

impl Memo {
    fn len(&self) -> usize {
        self.levels.values().map(CompileMap::len).sum()
    }

    fn heap_bytes(&self) -> usize {
        self.levels.capacity() * (size_of::<(usize, CompileMap<usize, Slot>)>() + 1)
            + self
                .levels
                .values()
                .map(|m| m.capacity() * (size_of::<(usize, Slot)>() + 1))
                .sum::<usize>()
    }

    /// Query the complete prefix first. A new prefix extends its parent at
    /// its lowest position, emitting the same products from high to low as
    /// the matrix tape requires.
    fn product<'t, F: Scalar>(
        &mut self,
        positions: usize,
        bits: usize,
        root: V<'t, F>,
        value: &impl Fn(usize) -> V<'t, F>,
    ) -> V<'t, F> {
        if positions == 0 {
            return root;
        }
        let bits = bits & positions;
        if let Some(&slot) = self
            .levels
            .get(&positions)
            .and_then(|level| level.get(&bits))
        {
            return V { t: root.t, s: slot };
        }
        let parent = self.product(positions & (positions - 1), bits, root, value);
        let pos = positions.trailing_zeros() as usize;
        let high = parent * value(pos);
        let result = if bits & (1 << pos) != 0 {
            high
        } else {
            parent - high
        };
        self.levels
            .entry(positions)
            .or_default()
            .insert(bits, result.s);
        result
    }
}

/// The `closed` key of a constant or geometric term: its source tag, target
/// r bits, map, ratio and whole active set (terms with the same ends but
/// different gaps differ).
#[derive(PartialEq, Eq, Hash)]
struct PatternKey {
    tag: u8,
    wb: Vec<usize>,
    map: Option<Vec<Option<usize>>>,
    q: [u8; 32],
    active: Vec<usize>,
}

impl PatternKey {
    /// Heap bytes (the memory profile).
    fn heap_bytes(&self) -> usize {
        size_of::<usize>() * (self.wb.capacity() + self.active.capacity())
            + self
                .map
                .as_ref()
                .map_or(0, |m| size_of::<Option<usize>>() * m.capacity())
    }
}

/// The `factors` key of a slot x step split's sums.
#[derive(PartialEq, Eq, Hash)]
enum FactorKey {
    /// The step sum: source tag, low target r bits, split point, step map.
    Step(u8, Vec<usize>, usize, Vec<Option<usize>>),
    /// The slot sum: source tag, high target r bits, split point, slot map
    /// and the slot coefficients over the first one.
    Slot(u8, Vec<usize>, usize, Vec<Option<usize>>, Vec<[u8; 32]>),
}

impl FactorKey {
    /// Heap bytes (the memory profile).
    fn heap_bytes(&self) -> usize {
        match self {
            FactorKey::Step(_, wb, _, ls) => {
                size_of::<usize>() * wb.capacity() + size_of::<Option<usize>>() * ls.capacity()
            }
            FactorKey::Slot(_, wb, _, hs, cs) => {
                size_of::<usize>() * wb.capacity()
                    + size_of::<Option<usize>>() * hs.capacity()
                    + size_of::<[u8; 32]>() * cs.capacity()
            }
        }
    }
}

/// The r-side of a term: the constant (no y bits), the own instance, or a link.
enum Target<'a, T> {
    One,
    Own(&'a [T]),
    Link(&'a [Option<usize>], &'a [T]),
}

/// Equality of public values (template coefficients and program constants)
/// in variable time: `a - b` is zero exactly when `a == b`.
#[inline]
fn same_public<F: Field>(a: F, b: F) -> bool {
    (a - b).is_zero_vartime()
}

/// `(c0, q)` with `coef[r] = c0 * q^r` on every active `r`, if the
/// coefficients are constant (`q = 1`) or geometric.
fn coef_pattern<F: Field>(coef: &[F], active: &[usize]) -> Option<(F, F)> {
    let first = *active.first()?;
    if active.iter().all(|r| same_public(coef[*r], coef[first])) {
        return Some((coef[first], F::ONE));
    }
    let second = *active.get(1)?;
    if second != first + 1 || coef[first].is_zero_vartime() {
        return None;
    }
    // A third consecutive r must hold c_1^2 / c_0: checked before inverting.
    if active.get(2) == Some(&(first + 2))
        && !same_public(coef[first + 2] * coef[first], coef[second].square())
    {
        return None;
    }
    let q = coef[second] * coef[first].invert().unwrap();
    let mut expect = coef[first];
    let mut at = first;
    for &r in active {
        while at < r {
            expect *= q;
            at += 1;
        }
        if !same_public(coef[r], expect) {
            return None;
        }
    }
    let c0 = if first == 0 {
        coef[first]
    } else {
        let q_inv = q.invert().unwrap();
        (0..first).fold(coef[first], |acc, _| acc * q_inv)
    };
    Some((c0, q))
}

/// `sum_r coef(r) E_x(r) E_y(map(r))` over the reading array's `r`, with
/// `xs`/`ys` the r bits (least significant first) of the row and the target
/// block: the closed forms of [`r_closed`], or one product chain per active
/// `r`.
fn r_sum<'t, F: Scalar>(
    rho: usize,
    r_count: usize,
    coef: &[F],
    target: &Target<'_, V<'t, F>>,
    xs: &[V<'t, F>],
    one: V<'t, F>,
) -> V<'t, F> {
    if let Some(v) = r_closed(rho, r_count, coef, target, xs, one) {
        return v;
    }
    let map_at = |r: usize| match target {
        Target::One | Target::Own(_) => Some(r),
        Target::Link(map, _) => map[r],
    };
    (0..r_count)
        .filter(|r| map_at(*r).is_some() && !coef[*r].is_zero_vartime())
        .fold(one.c(F::ZERO), |s, r| {
            let y = match target {
                Target::One => one,
                Target::Own(ys) => e_at(ys, r, one),
                Target::Link(map, ys) => e_at(ys, map[r].unwrap(), one),
            };
            s + e_at(xs, r, one) * y * coef[r]
        })
}

/// Closed forms of `sum_r coef(r) E_x(r) E_y(map(r))` over an interval of r
/// (any `r_count`) with constant or geometric coefficients, in O(rho) or
/// O(rho^2): the same instance, a broadcast of one target instance, a shift to
/// `r - 1` or `r + 1`, or one point. Interval sums are differences of prefix
/// sums over r's bits. `None` where only enumeration works.
fn r_closed<'t, F: Scalar>(
    rho: usize,
    r_count: usize,
    coef: &[F],
    target: &Target<'_, V<'t, F>>,
    xs: &[V<'t, F>],
    one: V<'t, F>,
) -> Option<V<'t, F>> {
    let n = 1usize << rho;
    let zero = one.c(F::ZERO);
    let map_at = |r: usize| -> Option<usize> {
        match target {
            Target::One | Target::Own(_) => Some(r),
            Target::Link(map, _) => map[r],
        }
    };
    let mapped: Vec<usize> = (0..r_count).filter(|r| map_at(*r).is_some()).collect();
    let active: Vec<usize> = mapped
        .iter()
        .copied()
        .filter(|r| !coef[*r].is_zero_vartime())
        .collect();
    if active.is_empty() {
        return Some(zero);
    }
    // A single active r: one point.
    if active.len() == 1 {
        let r = active[0];
        let y = match target {
            Target::One => one,
            Target::Own(ys) => e_at(ys, r, one),
            Target::Link(map, ys) => e_at(ys, map[r].unwrap(), one),
        };
        return Some(e_at(xs, r, one) * y * coef[r]);
    }
    // Closed forms sum the active r, which must form one interval [lo, hi)
    // (zero coefficients and unmapped r outside it contribute nothing).
    let (lo, hi) = (active[0], active[active.len() - 1] + 1);
    if hi - lo != active.len() {
        return None;
    }
    let (c0, q) = coef_pattern(coef, &active)?;
    let mut qpow = Vec::with_capacity(rho);
    let mut acc = q;
    for _ in 0..rho {
        qpow.push(acc);
        acc = acc.square();
    }
    // Bit t's weights for r_t = 0, 1: x alone, or x and y on equal bits
    // ((1 - x)(1 - y) = 1 - x - y + xy), with q^(2^t) where r_t = 1.
    let x_pairs = || -> Vec<(V<'t, F>, V<'t, F>)> {
        (0..rho).map(|t| (one - xs[t], xs[t] * qpow[t])).collect()
    };
    let same = |t: usize, ys: &[V<'t, F>]| -> (V<'t, F>, V<'t, F>) {
        let xy = xs[t] * ys[t];
        (one - xs[t] - ys[t] + xy, xy * qpow[t])
    };
    let interval = |pairs: &[(V<'t, F>, V<'t, F>)]| -> V<'t, F> {
        let below = if lo == 0 {
            zero
        } else {
            prefix_sum(pairs, lo, one)
        };
        prefix_sum(pairs, hi, one) - below
    };
    // sum_{r < count} q^r E_x(r) E_y(r -+ 1), by the lowest set bit k of r
    // (down: r = [H] 1 0^k, y = [H] 0 1^k) or the lowest zero bit (up:
    // r = [H] 0 1^k, y = [H] 1 0^k). H ranges over the bits above k with
    // r < count: H below count >> (k + 1), or equal to it when r's low part is
    // below the remainder.
    let shifted = |ys: &[V<'t, F>], down: bool, count: usize| -> V<'t, F> {
        let mut total = zero;
        let mut low = one;
        for k in 0..rho {
            let (at_k, below) = if down {
                (xs[k] * (one - ys[k]) * qpow[k], (one - xs[k]) * ys[k])
            } else {
                ((one - xs[k]) * ys[k], xs[k] * (one - ys[k]) * qpow[k])
            };
            let low_val = if down { 1usize << k } else { (1usize << k) - 1 };
            let (c_hi, rem) = (count >> (k + 1), count & ((1usize << (k + 1)) - 1));
            let bits_hi = rho - 1 - k;
            let pairs: Vec<(V<'t, F>, V<'t, F>)> = (k + 1..rho).map(|t| same(t, ys)).collect();
            let mut high = prefix_sum(&pairs, c_hi, one);
            if low_val < rem && c_hi < (1usize << bits_hi) {
                high = high
                    + pairs.iter().enumerate().fold(one, |p, (u, (g0, g1))| {
                        p * if (c_hi >> u) & 1 == 1 { *g1 } else { *g0 }
                    });
            }
            total = total + high * at_k * low;
            low = low * below;
        }
        total
    };
    match target {
        Target::One => Some(interval(&x_pairs()) * c0),
        Target::Own(ys) => Some(interval(&(0..rho).map(|t| same(t, ys)).collect::<Vec<_>>()) * c0),
        Target::Link(map, ys) => {
            let all_same = active.iter().all(|r| map[*r] == map[lo]);
            let identity = ys.len() == rho && active.iter().all(|r| map[*r] == Some(*r));
            let down = ys.len() == rho && lo >= 1 && active.iter().all(|r| map[*r] == Some(*r - 1));
            let up = ys.len() == rho && hi < n && active.iter().all(|r| map[*r] == Some(*r + 1));
            if all_same {
                Some(e_at(ys, map[lo].unwrap(), one) * interval(&x_pairs()) * c0)
            } else if identity {
                Some(interval(&(0..rho).map(|t| same(t, ys)).collect::<Vec<_>>()) * c0)
            } else if down || up {
                let below = if lo == 0 { zero } else { shifted(ys, down, lo) };
                Some((shifted(ys, down, hi) - below) * c0)
            } else {
                None
            }
        }
    }
}

/// A two-field factorization of a term over its active `r`: `r = h 2^lo + l`
/// on a product set `H x L`, target `r' = hs(h) 2^lo_t + ls(l)`, coefficient
/// `cs(h)`. The sum is then a slot sum times a step sum.
struct Split<F> {
    lo: usize,
    lo_t: usize,
    hs: Vec<Option<usize>>,
    ls: Vec<Option<usize>>,
    cs: Vec<F>,
}

/// The cheapest two-field factorization of a term, if one exists.
fn split_term<F: Field>(
    rho: usize,
    rho_t: usize,
    active: &[usize],
    coef: &[F],
    map_at: &dyn Fn(usize) -> Option<usize>,
) -> Option<Split<F>> {
    let mut best: Option<(usize, Split<F>)> = None;
    for lo in 1..rho {
        let (nh, nl) = (1usize << (rho - lo), 1usize << lo);
        let lmask = nl - 1;
        let mut hset = vec![false; nh];
        let mut lset = vec![false; nl];
        for &r in active {
            hset[r >> lo] = true;
            lset[r & lmask] = true;
        }
        let hn = hset.iter().filter(|b| **b).count();
        let ln = lset.iter().filter(|b| **b).count();
        if hn * ln != active.len() {
            continue;
        }
        'targets: for lo_t in 0..=rho_t {
            let tmask = (1usize << lo_t) - 1;
            let mut hs = vec![None; nh];
            let mut ls = vec![None; nl];
            let mut cs = vec![F::ZERO; nh];
            for &r in active {
                let (h, l) = (r >> lo, r & lmask);
                let t = map_at(r).expect("active r is mapped");
                let (th, tl) = (t >> lo_t, t & tmask);
                match hs[h] {
                    None => {
                        hs[h] = Some(th);
                        cs[h] = coef[r];
                    }
                    Some(x) => {
                        if x != th || !same_public(cs[h], coef[r]) {
                            continue 'targets;
                        }
                    }
                }
                match ls[l] {
                    None => ls[l] = Some(tl),
                    Some(x) => {
                        if x != tl {
                            continue 'targets;
                        }
                    }
                }
            }
            let cost = nh + nl + (1usize << lo_t) + (1usize << (rho_t - lo_t));
            if best.as_ref().is_none_or(|(c, _)| cost < *c) {
                best = Some((
                    cost,
                    Split {
                        lo,
                        lo_t,
                        hs,
                        ls,
                        cs,
                    },
                ));
            }
        }
    }
    best.map(|(_, s)| s)
}

/// One reader of a cell block in the `M(r_x, .)` plan: its template term
/// (array, row, matrix, term), its array's rho, and its family's instance
/// count when it reads the block from another family (every p reads it).
struct MReader<'a, F> {
    term: Reader,
    base: usize,
    /// The circuit already owns the coefficients at each source row.
    coef: CoefView<'a, F>,
    rho: usize,
    all_p: Option<usize>,
}

/// A read at source slot `r` of a template term. The same slot locates both
/// the coefficient in the template and the constraint row in the equality table.
#[derive(Clone, Copy, Default)]
struct MEntry {
    reader: u32,
    r: u32,
    kind: MCoef,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum MCoef {
    #[default]
    Add,
    Subtract,
    Multiply,
}

/// One placed cell block's part of the `M(r_x, .)` plan.
impl<F> MPlan<'_, F> {
    /// A bound on a plan's bytes: the plan, `n2 + 1` offsets, at most one
    /// entry per read, and the readers with their borrowed coefficients.
    fn bound(n2: usize, reads: usize, readers: usize) -> usize {
        size_of::<Self>()
            + (n2 + 1) * size_of::<u32>()
            + reads * size_of::<MEntry>()
            + readers * size_of::<MReader<F>>()
    }
}

struct MPlan<'a, F> {
    a2: usize,
    k2: usize,
    /// Entry range of each target r' (`2^rho + 1` offsets).
    offsets: Vec<u32>,
    /// The present rows reading each r', with each reader's rows together.
    entries: Vec<MEntry>,
    readers: Vec<MReader<'a, F>>,
}

/// Readers of the cell blocks: template terms, constant terms, sum terms.
struct Readers {
    readers: Vec<Vec<Vec<Reader>>>,
    one_readers: Vec<Reader>,
    all_readers: Vec<Vec<Vec<Reader>>>,
}

/// A placed block of `M(r_x, .)` and a bound on its flat plan's bytes.
struct MBlock {
    a2: usize,
    k2: usize,
    bytes: usize,
}

/// Flat plans of `M(r_x, .)` are built and dropped a group of consecutive
/// blocks at a time, of about this many bytes (a larger block alone). The
/// groups are live while the M table is written, at a wallet primary's
/// proving peak; the table is the same whatever their size.
const M_PLAN_GROUP: usize = 2 << 20;

/// The plan group size in force: [`M_PLAN_GROUP`], or the size a test set
/// ([`test_build::set_m_plan_group`]) to prove under the earlier one.
fn m_plan_group() -> usize {
    #[cfg(test)]
    if let Some(bytes) = test_build::m_plan_group() {
        return bytes;
    }
    M_PLAN_GROUP
}

/// Where a gathered term reads: instance bits `x` of a cell block sit at
/// `base + offset(x)`; the read instance keeps the reader's `p` within the
/// family (`carry`) and uses `p = 0` for a global array or the constant.
#[derive(Clone, Copy)]
struct GatherTarget {
    base: usize,
    lo: usize,
    hi: usize,
    rho: usize,
    carry: bool,
}

impl GatherTarget {
    /// Block offset of instance bits `x` (additive over disjoint bits).
    fn offset(&self, x: usize) -> usize {
        (x & ((1 << self.lo) - 1)) + ((x >> self.lo) << self.hi)
    }
    /// Witness position of the read instance `(p, 0)`.
    fn p_base(&self, p: usize) -> usize {
        self.base
            + if self.carry {
                self.offset(p << self.rho)
            } else {
                0
            }
    }
}

/// Rows of one gather task: larger row blocks are cut into runs of `p`.
const GATHER_SPAN: usize = 1 << 11;

/// One template row and matrix of the prover's gather: per present instance
/// `(p, r)`, `sums + sum_t coef_t(r) z[p_base_t(p) + offset_t(r')]`.
struct GatherJob {
    a: usize,
    j: usize,
    mat: usize,
    /// First constraint row of the block.
    base: usize,
}

/// A gather job's terms as the prover reads them, resolved when the job
/// runs (no per-term plan is retained): the terms with their factors, one
/// target per term (sum terms are computed separately), the sum terms.
struct JobTerms<'a, F> {
    lin: Vec<(TermView<'a, F>, Factor)>,
    targets: Vec<Option<GatherTarget>>,
    sums: Vec<usize>,
}

impl GatherJob {
    /// Instances `p` of `ps`, written to `out` (the row block from `ps.start`).
    /// `rs` lists the present r, `lin` holds the row's terms and `fv` each
    /// term's factor value (`None` for 1).
    #[allow(clippy::too_many_arguments)]
    fn run<F: Scalar, Z: ZRead<F> + ?Sized>(
        &self,
        ps: std::ops::Range<usize>,
        rho: usize,
        rs: &[u32],
        terms: &JobTerms<'_, F>,
        fv: &[Option<F>],
        z: &Z,
        sums: F,
        out: OutPtr<F>,
    ) {
        let mut pb = vec![0usize; terms.targets.len()];
        for p in ps {
            bases(&terms.targets, p, &mut pb);
            let row0 = self.base + (p << rho);
            for &r in rs {
                let r = r as usize;
                let acc = row_value(terms, r, fv, z, sums, &pb);
                // SAFETY: present rows of different jobs never coincide (the
                // layout places them apart), so writes do not overlap.
                unsafe { out.0.add(row0 + r).write(acc) };
            }
        }
    }
}

/// Each target's witness position of instance `(p, 0)`.
fn bases(targets: &[Option<GatherTarget>], p: usize, pb: &mut [usize]) {
    for (b, t) in pb.iter_mut().zip(targets) {
        *b = t.map_or(0, |target| target.p_base(p));
    }
}

/// A gather job's row value at instance `(p, r)`, `pb` holding [`bases`] of
/// p.
#[inline]
fn row_value<F: Scalar, Z: ZRead<F> + ?Sized>(
    terms: &JobTerms<'_, F>,
    r: usize,
    fv: &[Option<F>],
    z: &Z,
    sums: F,
    pb: &[usize],
) -> F {
    let mut acc = sums;
    for (ti, ((term, _), target)) in terms.lin.iter().zip(&terms.targets).enumerate() {
        let Some(target) = target else {
            continue;
        };
        let (coef, kind) = match term.coef {
            CoefView::Ones => (F::ONE, 1),
            CoefView::Slice(c) => {
                let coef = c[r];
                if bool::from(coef.is_zero()) {
                    continue;
                }
                let kind = if coef == F::ONE {
                    1
                } else if coef == -F::ONE {
                    2
                } else {
                    0
                };
                (coef, kind)
            }
        };
        let rr = match term.src {
            SrcView::One => Some(0),
            SrcView::Own(_) => Some(r),
            SrcView::Link { map, .. } => map.at(r),
            SrcView::All { .. } => unreachable!("sum targets are absent"),
        };
        let Some(rr) = rr else {
            continue;
        };
        let v = z.z(pb[ti] + target.offset(rr));
        match (fv[ti], kind) {
            (None, 1) => acc += v,
            (None, 2) => acc -= v,
            (None, _) => acc += coef * v,
            (Some(f), 1) => acc += f * v,
            (Some(f), 2) => acc -= f * v,
            (Some(f), _) => acc += f * (coef * v),
        }
    }
    acc
}

impl GatherJob {
    /// The job's present rows within `rows` (instances `p < count`, `r`
    /// present by `rfield`), written to `out[row - rows.start]`.
    #[allow(clippy::too_many_arguments)]
    fn run_range<F: Scalar, Z: ZRead<F> + ?Sized>(
        &self,
        rows: std::ops::Range<usize>,
        count: usize,
        rho: usize,
        rfield: (usize, usize, usize),
        terms: &JobTerms<'_, F>,
        fv: &[Option<F>],
        z: &Z,
        sums: F,
        out: &mut [F],
    ) {
        if rows.end <= self.base {
            return;
        }
        let first = rows.start.saturating_sub(self.base) >> rho;
        let last = ((rows.end - self.base).div_ceil(1 << rho)).min(count);
        let mut pb = vec![0usize; terms.targets.len()];
        for p in first..last {
            let row0 = self.base + (p << rho);
            let lo = rows.start.saturating_sub(row0);
            let hi = (rows.end - row0).min(1 << rho);
            bases(&terms.targets, p, &mut pb);
            for r in (lo..hi).filter(|r| field_present(rfield, *r)) {
                out[row0 + r - rows.start] = row_value(terms, r, fv, z, sums, &pb);
            }
        }
    }
}

/// `z = (w || io)` as the gather reads it: a slice, or the prover's rows and
/// io tail.
trait ZRead<F>: Sync {
    fn z(&self, i: usize) -> F;
}

impl<F: Scalar> ZRead<F> for [F] {
    #[inline]
    fn z(&self, i: usize) -> F {
        self[i]
    }
}

impl<F: Scalar> ZRead<F> for crate::kern::ZView<'_, '_, F> {
    #[inline]
    fn z(&self, i: usize) -> F {
        self.get(i)
    }
}

/// The gather's output column, written by jobs at disjoint rows.
#[derive(Clone, Copy)]
struct OutPtr<F>(*mut F);
unsafe impl<F: Send> Send for OutPtr<F> {}
unsafe impl<F: Sync> Sync for OutPtr<F> {}
impl<F> OutPtr<F> {
    /// Caller guarantees an in-bounds element with no concurrent access.
    unsafe fn write(&self, index: usize, value: F) {
        unsafe {
            self.0.add(index).write(value);
        }
    }
}

/// The dense half of a [`crate::kern::Split`] table under construction, with
/// the runs written marked.
struct SplitDense<'a, F> {
    dense: OutPtr<F>,
    half: usize,
    written: &'a [std::sync::atomic::AtomicU64],
}

impl<F: Scalar> crate::kern::Entries<F> for SplitDense<'_, F> {
    /// The run marked last.
    type Local = usize;
    fn local(&self) -> usize {
        usize::MAX
    }
    fn put(&self, last: &mut usize, pos: usize, value: F) {
        assert!(pos < self.half, "a dense M entry");
        let s = pos / crate::kern::SEGMENT;
        if s != *last {
            self.written[s / 64].fetch_or(1 << (s % 64), std::sync::atomic::Ordering::Relaxed);
            *last = s;
        }
        // SAFETY: in the half's bounds; each plan owns a distinct placed
        // cell block and jobs partition that block's instances.
        unsafe {
            self.dense.write(pos, value);
        }
    }
    fn absorb(&self, _: usize) {}
}

// Four independent Montgomery inversions per full batch. This bound
// depends only on the public layout and retains parallel work for phones.
const INVERSION_CHUNK: usize = 4096;
const MAX_HELPER_BATCH: usize = 4 * INVERSION_CHUNK;

#[derive(Clone, Copy)]
struct HelperSlot<F> {
    index: usize,
    denominator: F,
    numerator: F,
    prefix: F,
}
impl<F: Field> Default for HelperSlot<F> {
    fn default() -> Self {
        Self {
            index: 0,
            denominator: F::ZERO,
            numerator: F::ZERO,
            prefix: F::ZERO,
        }
    }
}
impl<F: Field> zeroize::DefaultIsZeroes for HelperSlot<F> {}

fn write_helper_batch<F: Field, W: Cells<F> + ?Sized>(
    slots: &mut Vec<HelperSlot<F>>,
    witness: &mut W,
) {
    use zeroize::Zeroize;
    slots.par_chunks_mut(INVERSION_CHUNK).for_each(|chunk| {
        let mut product = F::ONE;
        for slot in chunk.iter_mut() {
            slot.prefix = product;
            product *= slot.denominator;
        }
        let mut inverse = product.invert().expect("no zero denominators");
        for slot in chunk.iter_mut().rev() {
            slot.numerator *= inverse * slot.prefix;
            inverse *= slot.denominator;
        }
    });
    for slot in slots.iter() {
        witness.set_cell(slot.index, slot.numerator);
    }
    slots.as_mut_slice().zeroize();
    slots.clear();
}

// ---------------------------------------------------------------------------
// The compiled matrix evaluation: a straight-line program over the challenge
// point, built once per circuit. Its products of two slots are what a
// verifier circuit synthesizes (one constraint each); products by a
// constant, sums and differences are free there.

/// The challenge factor of a LogUp row term.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Factor {
    One,
    /// `alpha - c` (a table id + 1).
    AlphaMinus(u64),
    /// `-beta^e`.
    NegBeta(usize),
}

/// A program slot: the inputs, then one per instruction.
type Slot = u32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Op {
    Add(Slot, Slot),
    Sub(Slot, Slot),
    Mul(Slot, Slot),
    /// Times a constant of the pool.
    Scale(Slot, u32),
    /// A constant of the pool.
    Const(u32),
}

impl Op {
    /// Hash for sharing one exact compiler instruction. Its operands live in
    /// the instruction arena for the entire lifetime of the lookup table.
    fn compiler_hash(self) -> u64 {
        use std::hash::Hasher as _;
        let [tag, a, b] = program_artifact::op_words(self);
        let mut h = CompileHasher::default();
        h.write_u64((u64::from(a) << 32) | u64::from(b));
        h.write_u32(tag);
        h.finish()
    }

    /// Rename operand slots, preserving constant-pool indices.
    fn map_slots(self, slot: impl Fn(Slot) -> Slot) -> Self {
        match self {
            Self::Add(a, b) => Self::Add(slot(a), slot(b)),
            Self::Sub(a, b) => Self::Sub(slot(a), slot(b)),
            Self::Mul(a, b) => Self::Mul(slot(a), slot(b)),
            Self::Scale(a, k) => Self::Scale(slot(a), k),
            Self::Const(k) => Self::Const(k),
        }
    }
}

/// A circuit's compiled matrix evaluation: borrowed from a built circuit, or
/// a reference to an installed program's mounted tape.
enum PlanRef<'a, F> {
    Own(&'a Tape<F>),
    Mounted(std::sync::Arc<Tape<F>>),
}

impl<F> std::ops::Deref for PlanRef<'_, F> {
    type Target = Tape<F>;

    fn deref(&self) -> &Tape<F> {
        match self {
            PlanRef::Own(tape) => tape,
            PlanRef::Mounted(tape) => tape,
        }
    }
}

/// Public matrix program. The register instructions also determine the
/// canonical slot instructions used by the manifest and transport.
pub struct Tape<F> {
    inputs: usize,
    pool: Vec<F>,
    /// Derived only from the public pool when a native batch first needs it.
    word_scales: OnceLock<Vec<WordScale>>,
    out: [Slot; 3],
    /// Products of two slots.
    pub muls: usize,
    /// Products by a constant.
    pub scales: usize,
    /// The same program over reused registers, for many points at once.
    regs: Regs,
}

/// The magnitude of a public scale when it fits in one machine word.
#[derive(Clone, Copy)]
enum WordScale {
    Positive(u64),
    Negative(u64),
    Full,
}

impl WordScale {
    fn of<F: PastaField>(constant: F) -> Self {
        if let [word, 0, 0, 0] = constant.to_canonical_limbs() {
            Self::Positive(word)
        } else if let [word, 0, 0, 0] = (-constant).to_canonical_limbs() {
            Self::Negative(word)
        } else {
            Self::Full
        }
    }
}

/// Apply one public coefficient across independent native evaluation points.
trait ScalePool<F>: Sync {
    fn scale<const L: usize>(&self, x: &[F; L], k: usize) -> [F; L];
}

impl<F: Field> ScalePool<F> for [F] {
    fn scale<const L: usize>(&self, x: &[F; L], k: usize) -> [F; L] {
        let c = self[k];
        std::array::from_fn(|l| x[l] * c)
    }
}

struct PastaScales<'a, F> {
    pool: &'a [F],
    words: &'a [WordScale],
}

impl<F: PastaField> ScalePool<F> for PastaScales<'_, F> {
    fn scale<const L: usize>(&self, x: &[F; L], k: usize) -> [F; L] {
        match self.words[k] {
            WordScale::Positive(word) => std::array::from_fn(|l| x[l].mul_u64(word)),
            WordScale::Negative(word) => std::array::from_fn(|l| -x[l].mul_u64(word)),
            WordScale::Full => self.pool.scale(x, k),
        }
    }
}

/// In-memory register instructions. The public artifact always uses its own
/// canonical slot encoding. A larger register or constant index keeps the
/// full-width representation.
enum RegisterInstructions {
    Packed(Vec<u64>),
    Wide(Vec<(Op, Slot)>),
}

impl RegisterInstructions {
    const BITS: u32 = 20;
    const MASK: u32 = (1 << Self::BITS) - 1;

    fn new(
        instructions: impl ExactSizeIterator<Item = (Op, Slot)>,
        count: u32,
        max_constant: u32,
    ) -> Self {
        if count > Self::MASK + 1 || max_constant > Self::MASK {
            return Self::Wide(instructions.collect());
        }
        Self::Packed(
            instructions
                .map(|(op, dest)| {
                    let [tag, a, b] = program_artifact::op_words(op);
                    assert!(tag < 16 && a <= Self::MASK && b <= Self::MASK && dest <= Self::MASK);
                    u64::from(tag) << (3 * Self::BITS)
                        | u64::from(dest) << (2 * Self::BITS)
                        | u64::from(a) << Self::BITS
                        | u64::from(b)
                })
                .collect(),
        )
    }

    fn len(&self) -> usize {
        match self {
            Self::Packed(words) => words.len(),
            Self::Wide(instructions) => instructions.len(),
        }
    }

    fn iter(&self) -> impl ExactSizeIterator<Item = (Op, Slot)> + '_ {
        (0..self.len()).map(|i| match self {
            Self::Packed(words) => {
                let word = words[i];
                let dest = (word >> (2 * Self::BITS)) as u32 & Self::MASK;
                let a = (word >> Self::BITS) as u32 & Self::MASK;
                let b = word as u32 & Self::MASK;
                let op = match word >> (3 * Self::BITS) {
                    0 => Op::Add(a, b),
                    1 => Op::Sub(a, b),
                    2 => Op::Mul(a, b),
                    3 => Op::Scale(a, b),
                    4 => Op::Const(a),
                    _ => unreachable!("internal register opcode"),
                };
                (op, dest)
            }
            Self::Wide(instructions) => instructions[i],
        })
    }
}

/// A tape in register form: a slot's register is free again once its last
/// reader has run, so a batch of points keeps `count` values per point
/// rather than one per slot.
struct Regs {
    count: usize,
    /// The register of each input slot.
    inputs: Vec<Slot>,
    /// Each instruction over registers, with the register it writes.
    ops: RegisterInstructions,
    out: [Slot; 3],
}

/// An instruction's distinct operand slots.
fn operands(op: Op) -> ([Slot; 2], usize) {
    match op {
        Op::Add(a, b) | Op::Sub(a, b) | Op::Mul(a, b) => ([a, b], if a == b { 1 } else { 2 }),
        Op::Scale(a, _) => ([a, a], 1),
        Op::Const(_) => ([0, 0], 0),
    }
}

impl Regs {
    fn of(inputs: usize, ops: &[Op], out: [Slot; 3]) -> Regs {
        let n = inputs + ops.len();
        // Store last uses in the same width as the instruction operands. The
        // slot just past the program keeps outputs live through the last write.
        let end = Slot::try_from(n).expect("tape fits its slot representation");
        assert!(end < Slot::MAX, "reserve one unused-slot marker");
        let mut last = vec![Slot::MAX; n];
        let mut max_constant = 0;
        for (i, op) in ops.iter().enumerate() {
            if let Op::Scale(_, k) | Op::Const(k) = *op {
                max_constant = max_constant.max(k);
            }
            let (src, k) = operands(*op);
            for a in &src[..k] {
                last[*a as usize] = (inputs + i) as Slot;
            }
        }
        for o in out {
            last[o as usize] = end;
        }
        let alloc = |free: &mut Vec<Slot>, count: &mut Slot| -> Slot {
            free.pop().unwrap_or_else(|| {
                *count += 1;
                *count - 1
            })
        };
        let (mut reg, mut free, mut count) = (vec![0 as Slot; n], Vec::new(), 0 as Slot);
        for r in reg.iter_mut().take(inputs) {
            *r = alloc(&mut free, &mut count);
        }
        for j in 0..inputs {
            if last[j] == Slot::MAX {
                free.push(reg[j]);
            }
        }
        for (i, op) in ops.iter().enumerate() {
            let s = inputs + i;
            // Operands read for the last time give their registers back
            // first, so the result may take one (each lane reads its
            // operands before it writes).
            let (src, k) = operands(*op);
            for a in &src[..k] {
                if last[*a as usize] == s as Slot {
                    free.push(reg[*a as usize]);
                }
            }
            let d = alloc(&mut free, &mut count);
            reg[s] = d;
            if last[s] == Slot::MAX {
                free.push(d);
            }
        }
        drop(last);
        drop(free);
        let rops = RegisterInstructions::new(
            ops.iter()
                .enumerate()
                .map(|(i, op)| (op.map_slots(|s| reg[s as usize]), reg[inputs + i])),
            count,
            max_constant,
        );
        Regs {
            count: count as usize,
            inputs: reg[..inputs].to_vec(),
            ops: rops,
            out: out.map(|o| reg[o as usize]),
        }
    }
}

/// A lane width set by `set_q_lanes` (0: none).
static Q_LANES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Sets the lane width of `Tape::run_many` for timing (4, 8 or 16; 0 goes
/// back to `ZKS_Q_LANES` or the default).
pub fn set_q_lanes(lanes: usize) {
    Q_LANES.store(lanes, std::sync::atomic::Ordering::Relaxed);
}

/// Points per lane group of `Tape::run_many` (`set_q_lanes`, else
/// `ZKS_Q_LANES`: 4, 8 or 16; default 4, selected from earlier interleaved
/// measurements). The benchmark compares widths because timings depend on load.
fn q_lanes() -> usize {
    match Q_LANES.load(std::sync::atomic::Ordering::Relaxed) {
        0 => std::env::var("ZKS_Q_LANES")
            .ok()
            .and_then(|v| v.parse().ok())
            .filter(|l| [4, 8, 16].contains(l))
            .unwrap_or(4),
        lanes => lanes,
    }
}

impl<F: Scalar> Tape<F> {
    /// Replay the latest slot written to each register to recover every
    /// canonical instruction. Operands must be resolved before overwriting
    /// a destination that aliases a last-use input.
    fn slot_instructions(&self) -> impl ExactSizeIterator<Item = Op> + '_ {
        let mut slots = vec![0; self.regs.count];
        for (input, &register) in self.regs.inputs.iter().enumerate() {
            slots[register as usize] = input as Slot;
        }
        self.regs
            .ops
            .iter()
            .enumerate()
            .map(move |(i, (op, dest))| {
                let original = op.map_slots(|r| slots[r as usize]);
                slots[dest as usize] = (self.inputs + i) as Slot;
                original
            })
    }

    /// Registers of the batched form.
    pub fn registers(&self) -> usize {
        self.regs.count
    }

    /// `run` at up to `L` points at once: every instruction over the lanes
    /// of its registers (independent products, no dispatch per point).
    fn run_lanes<const L: usize>(&self, points: &[impl AsRef<[F]>]) -> Vec<(F, F, F)> {
        let mut registers = vec![F::ZERO; self.registers() * L];
        self.run_lanes_with::<L>(points, &mut registers, self.pool.as_slice())
    }

    fn run_lanes_with<const L: usize>(
        &self,
        points: &[impl AsRef<[F]>],
        registers: &mut [F],
        scales: &(impl ScalePool<F> + ?Sized),
    ) -> Vec<(F, F, F)> {
        assert!(points.len() <= L, "at most one point per lane");
        let (r, _) = registers.as_chunks_mut::<L>();
        let rg = &self.regs;
        for (j, &g) in rg.inputs.iter().enumerate() {
            for (l, p) in points.iter().enumerate() {
                r[g as usize][l] = p.as_ref()[j];
            }
        }
        for (op, d) in rg.ops.iter() {
            let v: [F; L] = match op {
                Op::Add(a, b) => {
                    let (x, y) = (&r[a as usize], &r[b as usize]);
                    std::array::from_fn(|l| x[l] + y[l])
                }
                Op::Sub(a, b) => {
                    let (x, y) = (&r[a as usize], &r[b as usize]);
                    std::array::from_fn(|l| x[l] - y[l])
                }
                Op::Mul(a, b) => {
                    let (x, y) = (&r[a as usize], &r[b as usize]);
                    std::array::from_fn(|l| x[l] * y[l])
                }
                Op::Scale(a, k) => scales.scale(&r[a as usize], k as usize),
                Op::Const(k) => [self.pool[k as usize]; L],
            };
            r[d as usize] = v;
        }
        let o = rg.out.map(|g| g as usize);
        (0..points.len())
            .map(|l| (r[o[0]][l], r[o[1]][l], r[o[2]][l]))
            .collect()
    }

    /// Keep one register file per worker and reuse it for every lane group
    /// that worker claims. Workers claim the next group from a shared
    /// counter, so cores of unequal speed (a phone's performance and
    /// efficiency cores) share the groups by speed instead of a fixed split.
    /// At most `max_concurrent_lanes / L` register files exist at once. The
    /// tape and points are public; the outputs are put back in point order.
    /// Split a short final group into exact widths so it costs one field
    /// operation per occupied lane for each arithmetic instruction.
    fn run_groups<const L: usize>(
        &self,
        points: &[Vec<F>],
        max_concurrent_lanes: usize,
        scales: &(impl ScalePool<F> + ?Sized),
    ) -> Vec<(F, F, F)> {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let full = points.len() / L;
        let mut remainder = &points[full * L..];
        let mut tail = Vec::new();
        for width in [8, 4, 3, 2, 1] {
            if remainder.len() >= width {
                let (group, rest) = remainder.split_at(width);
                tail.push(group);
                remainder = rest;
            }
        }
        debug_assert!(remainder.is_empty());
        let groups = full + tail.len();
        let workers = (max_concurrent_lanes / L)
            .max(1)
            .min(rayon::current_num_threads())
            .min(groups);
        let next = AtomicUsize::new(0);
        let mut claimed: Vec<(usize, Vec<(F, F, F)>)> = (0..workers)
            .into_par_iter()
            .flat_map_iter(|_| {
                let mut registers = None;
                let mut out = Vec::new();
                loop {
                    let group = next.fetch_add(1, Ordering::Relaxed);
                    if group >= groups {
                        break;
                    }
                    let lanes = if group < full {
                        &points[group * L..(group + 1) * L]
                    } else {
                        tail[group - full]
                    };
                    // Claimed groups have nonincreasing widths. The first
                    // allocation is sufficient for this worker's entire run.
                    let r = registers
                        .get_or_insert_with(|| vec![F::ZERO; self.registers() * lanes.len()]);
                    let values = match lanes.len() {
                        width if width == L => self.run_lanes_with::<L>(lanes, r, scales),
                        8 => self.run_lanes_with::<8>(lanes, r, scales),
                        4 => self.run_lanes_with::<4>(lanes, r, scales),
                        3 => self.run_lanes_with::<3>(lanes, r, scales),
                        2 => self.run_lanes_with::<2>(lanes, r, scales),
                        1 => self.run_lanes_with::<1>(lanes, r, scales),
                        _ => unreachable!("unsupported tail width"),
                    };
                    out.push((group, values));
                }
                out
            })
            .collect();
        claimed.sort_unstable_by_key(|(group, _)| *group);
        claimed.into_iter().flat_map(|(_, values)| values).collect()
    }

    /// Evaluate in order. Bound the simultaneous register files independently
    /// of the Rayon pool size. A single scalar file is always necessary.
    pub fn run_many(&self, points: &[Vec<F>]) -> Vec<(F, F, F)> {
        self.run_many_with(points, self.pool.as_slice())
    }

    fn pasta_scales(&self) -> PastaScales<'_, F>
    where
        F: PastaField,
    {
        PastaScales {
            pool: &self.pool,
            words: self
                .word_scales
                .get_or_init(|| self.pool.iter().copied().map(WordScale::of).collect()),
        }
    }

    fn run_many_with(
        &self,
        points: &[Vec<F>],
        scales: &(impl ScalePool<F> + ?Sized),
    ) -> Vec<(F, F, F)> {
        assert!(
            points.iter().all(|p| p.len() == self.inputs),
            "one value per input slot"
        );
        const REGISTER_BUDGET_BYTES: usize = 64 << 20;
        let scalar_bytes = self.registers().saturating_mul(size_of::<F>()).max(1);
        let max_lanes = (REGISTER_BUDGET_BYTES / scalar_bytes).max(1);
        match q_lanes().min(max_lanes) {
            16.. => self.run_groups::<16>(points, max_lanes, scales),
            8.. => self.run_groups::<8>(points, max_lanes, scales),
            4.. => self.run_groups::<4>(points, max_lanes, scales),
            _ => self.run_groups::<1>(points, max_lanes, scales),
        }
    }

    pub fn run(&self, inputs: &[F]) -> (F, F, F) {
        assert_eq!(inputs.len(), self.inputs, "one value per input slot");
        self.run_lanes::<1>(&[inputs])[0]
    }
}

/// A program's words in its digest ([`UniformCircuit::program_digest`]):
/// input count, instruction count, the constant pool, each instruction and
/// the outputs.
fn hash_tape<F: Scalar>(
    h: &mut blake3::Hasher,
    inputs: usize,
    ops_len: usize,
    pool: &[F],
    ops: impl Iterator<Item = Op>,
    out: [Slot; 3],
) {
    let word = |h: &mut blake3::Hasher, v: usize| {
        h.update(&(v as u64).to_le_bytes());
    };
    word(h, inputs);
    word(h, ops_len);
    word(h, pool.len());
    for value in pool {
        h.update(&value.to_repr());
    }
    // BLAKE3 can compress complete chunks when the nine-byte instructions
    // arrive together. The digest retains the original tag and LE32 operands.
    let mut batch = [[0u8; 9]; 256];
    let mut buffered = 0;
    let mut n = 0;
    for op in ops {
        let [tag, a, b] = program_artifact::op_words(op);
        let record = &mut batch[buffered];
        record[0] = tag as u8;
        record[1..5].copy_from_slice(&a.to_le_bytes());
        record[5..9].copy_from_slice(&b.to_le_bytes());
        buffered += 1;
        n += 1;
        if buffered == batch.len() {
            h.update(batch.as_flattened());
            buffered = 0;
        }
    }
    h.update(batch[..buffered].as_flattened());
    assert_eq!(n, ops_len, "every counted instruction hashed");
    for o in out {
        h.update(&o.to_le_bytes());
    }
}

/// A fixed-key hasher for the matrix compiler's lookup-only maps. Their keys
/// are public program structure (slots, pool indices, bit positions, public
/// coefficients), and no compiler map is iterated in an order the program
/// depends on, so the hasher changes neither the instructions nor the pool,
/// only the time to find an entry. Words fold Fx-style and finish with the
/// MurmurHash3 mixer, so every key bit reaches the bucket bits.
#[derive(Clone, Copy, Default)]
struct CompileHasher(u64);

impl std::hash::Hasher for CompileHasher {
    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        let mut words = bytes.chunks_exact(8);
        for word in &mut words {
            self.write_u64(u64::from_le_bytes(word.try_into().expect("an 8-byte word")));
        }
        let rest = words.remainder();
        if !rest.is_empty() {
            let mut last = [0u8; 8];
            last[..rest.len()].copy_from_slice(rest);
            self.write_u64(u64::from_le_bytes(last));
        }
    }
    #[inline]
    fn write_u8(&mut self, v: u8) {
        self.write_u64(u64::from(v));
    }
    #[inline]
    fn write_u16(&mut self, v: u16) {
        self.write_u64(u64::from(v));
    }
    #[inline]
    fn write_u32(&mut self, v: u32) {
        self.write_u64(u64::from(v));
    }
    #[inline]
    fn write_u64(&mut self, v: u64) {
        self.0 = (self.0.rotate_left(5) ^ v).wrapping_mul(0x517c_c1b7_2722_0a95);
    }
    #[inline]
    fn write_usize(&mut self, v: usize) {
        self.write_u64(v as u64);
    }
    #[inline]
    fn finish(&self) -> u64 {
        let mut h = self.0;
        h ^= h >> 33;
        h = h.wrapping_mul(0xff51_afd7_ed55_8ccd);
        h ^= h >> 33;
        h = h.wrapping_mul(0xc4ce_b9fe_1a85_ec53);
        h ^ (h >> 33)
    }
}

/// A map of the matrix compiler ([`CompileHasher`]).
type CompileMap<K, V> = HashMap<K, V, std::hash::BuildHasherDefault<CompileHasher>>;

/// Builds a program: folds constants, shares equal instructions, and drops
/// what the outputs never read.
struct Builder<F> {
    inputs: usize,
    ops: Vec<Op>,
    pool: Vec<F>,
    pool_index: CompileMap<[u8; 32], u32>,
    const_slot: CompileMap<u32, Slot>,
    // The arena owns each full instruction. Its index is the only payload
    // needed after Swiss-table fingerprints find a candidate.
    shared: hashbrown::HashTable<u32>,
    /// Products of two slots emitted so far (before dead-code removal).
    muls: usize,
}

/// Sentinel for an instruction removed during slot renumbering.
const UNKNOWN: u32 = u32::MAX;

impl<F: Scalar> Builder<F> {
    fn new(inputs: usize) -> Self {
        Builder {
            inputs,
            ops: Vec::new(),
            pool: Vec::new(),
            pool_index: CompileMap::default(),
            const_slot: CompileMap::default(),
            shared: Default::default(),
            muls: 0,
        }
    }

    fn op(&self, s: Slot) -> Option<Op> {
        (s as usize).checked_sub(self.inputs).map(|i| self.ops[i])
    }

    fn known(&self, s: Slot) -> Option<F> {
        match self.op(s) {
            Some(Op::Const(k)) => Some(self.pool[k as usize]),
            _ => None,
        }
    }

    fn pool(&mut self, c: F) -> u32 {
        let key = c.to_repr();
        if let Some(&k) = self.pool_index.get(&key) {
            return k;
        }
        let k = self.pool.len() as u32;
        self.pool.push(c);
        self.pool_index.insert(key, k);
        k
    }

    fn konst(&mut self, c: F) -> Slot {
        let k = self.pool(c);
        if let Some(&s) = self.const_slot.get(&k) {
            return s;
        }
        let s = (self.inputs + self.ops.len()) as Slot;
        self.ops.push(Op::Const(k));
        self.const_slot.insert(k, s);
        s
    }

    fn shared(&mut self, op: Op) -> Slot {
        let ops = &mut self.ops;
        let entry = self.shared.entry(
            op.compiler_hash(),
            |&i| ops[i as usize] == op,
            |&i| ops[i as usize].compiler_hash(),
        );
        let index = entry.or_insert_with(|| {
            let i = ops.len() as u32;
            ops.push(op);
            if matches!(op, Op::Mul(..)) {
                self.muls += 1;
            }
            i
        });
        self.inputs as Slot + *index.get()
    }

    fn add(&mut self, a: Slot, b: Slot) -> Slot {
        match (self.known(a), self.known(b)) {
            (Some(x), Some(y)) => return self.konst(x + y),
            (Some(x), _) if x.is_zero_vartime() => return b,
            (_, Some(y)) if y.is_zero_vartime() => return a,
            _ => {}
        }
        // (p - q) + q = p.
        if let Some(Op::Sub(p, q)) = self.op(a)
            && q == b
        {
            return p;
        }
        if let Some(Op::Sub(p, q)) = self.op(b)
            && q == a
        {
            return p;
        }
        let (a, b) = (a.min(b), a.max(b));
        self.shared(Op::Add(a, b))
    }

    fn sub(&mut self, a: Slot, b: Slot) -> Slot {
        if a == b {
            return self.konst(F::ZERO);
        }
        match (self.known(a), self.known(b)) {
            (Some(x), Some(y)) => return self.konst(x - y),
            (_, Some(y)) if y.is_zero_vartime() => return a,
            _ => {}
        }
        self.shared(Op::Sub(a, b))
    }

    fn mul(&mut self, a: Slot, b: Slot) -> Slot {
        match (self.known(a), self.known(b)) {
            (Some(x), Some(y)) => return self.konst(x * y),
            (Some(x), _) => return self.scale(b, x),
            (_, Some(y)) => return self.scale(a, y),
            _ => {}
        }
        let (a, b) = (a.min(b), a.max(b));
        self.shared(Op::Mul(a, b))
    }

    fn scale(&mut self, a: Slot, c: F) -> Slot {
        if c.is_zero_vartime() {
            return self.konst(F::ZERO);
        }
        if same_public(c, F::ONE) {
            return a;
        }
        if let Some(x) = self.known(a) {
            return self.konst(x * c);
        }
        if let Some(Op::Scale(b, k)) = self.op(a) {
            let c2 = self.pool[k as usize] * c;
            return self.scale(b, c2);
        }
        if same_public(c, -F::ONE) {
            let z = self.konst(F::ZERO);
            return self.sub(z, a);
        }
        let k = self.pool(c);
        self.shared(Op::Scale(a, k))
    }

    /// The slots `out` reads (directly or not), renumbered in order with
    /// unread instructions dropped: each slot's new number ([`UNKNOWN`] for
    /// a dropped one) and the number of instructions kept.
    fn renumbering(&self, out: [Slot; 3]) -> (Vec<Slot>, usize) {
        let (ni, n) = (self.inputs, self.inputs + self.ops.len());
        let mut live = vec![false; n];
        for o in out {
            live[o as usize] = true;
        }
        for s in (ni..n).rev() {
            if !live[s] {
                continue;
            }
            match self.ops[s - ni] {
                Op::Add(a, b) | Op::Sub(a, b) | Op::Mul(a, b) => {
                    live[a as usize] = true;
                    live[b as usize] = true;
                }
                Op::Scale(a, _) => live[a as usize] = true,
                Op::Const(_) => {}
            }
        }
        let mut at: Vec<Slot> = (0..ni as Slot).collect();
        at.resize(n, UNKNOWN);
        let mut kept = 0;
        for s in ni..n {
            if live[s] {
                at[s] = (ni + kept) as Slot;
                kept += 1;
            }
        }
        (at, kept)
    }

    /// The kept instructions over the new slot numbers, in order.
    fn kept<'b>(&'b self, at: &'b [Slot]) -> impl Iterator<Item = Op> + 'b {
        let ni = self.inputs;
        let r = move |x: Slot| at[x as usize];
        self.ops
            .iter()
            .enumerate()
            .filter(move |(i, _)| at[ni + i] != UNKNOWN)
            .map(move |(_, op)| op.map_slots(r))
    }

    /// The program's digest words ([`hash_tape`]) without building the
    /// program: only the renumbering is allocated.
    fn hash_into(&self, h: &mut blake3::Hasher, out: [Slot; 3]) {
        let (at, kept) = self.renumbering(out);
        hash_tape(
            h,
            self.inputs,
            kept,
            &self.pool,
            self.kept(&at),
            out.map(|o| at[o as usize]),
        );
    }

    /// The program computing `out`: unread instructions dropped, slots
    /// renumbered.
    fn finish(self, out: [Slot; 3]) -> Tape<F> {
        let ni = self.inputs;
        let (at, kept) = self.renumbering(out);
        let mut ops = Vec::with_capacity(kept);
        let (mut muls, mut scales) = (0, 0);
        for op in self.kept(&at) {
            match op {
                Op::Mul(..) => muls += 1,
                Op::Scale(..) => scales += 1,
                _ => {}
            }
            ops.push(op);
        }
        let out = out.map(|o| at[o as usize]);
        let regs = Regs::of(ni, &ops, out);
        Tape {
            inputs: ni,
            pool: self.pool,
            word_scales: OnceLock::new(),
            out,
            muls,
            scales,
            regs,
        }
    }
}

/// A slot of the program being built, with the arithmetic operators.
#[derive(Clone, Copy)]
struct V<'t, F: Scalar> {
    t: &'t RefCell<Builder<F>>,
    s: Slot,
}

impl<'t, F: Scalar> V<'t, F> {
    fn lift(t: &'t RefCell<Builder<F>>, c: F) -> Self {
        V {
            t,
            s: t.borrow_mut().konst(c),
        }
    }
    /// A constant of the same program.
    fn c(self, c: F) -> Self {
        Self::lift(self.t, c)
    }
}

impl<'t, F: Scalar> Add for V<'t, F> {
    type Output = Self;
    fn add(self, o: Self) -> Self {
        V {
            t: self.t,
            s: self.t.borrow_mut().add(self.s, o.s),
        }
    }
}

impl<'t, F: Scalar> Sub for V<'t, F> {
    type Output = Self;
    fn sub(self, o: Self) -> Self {
        V {
            t: self.t,
            s: self.t.borrow_mut().sub(self.s, o.s),
        }
    }
}

impl<'t, F: Scalar> Mul for V<'t, F> {
    type Output = Self;
    fn mul(self, o: Self) -> Self {
        V {
            t: self.t,
            s: self.t.borrow_mut().mul(self.s, o.s),
        }
    }
}

impl<'t, F: Scalar> Mul<F> for V<'t, F> {
    type Output = Self;
    fn mul(self, c: F) -> Self {
        V {
            t: self.t,
            s: self.t.borrow_mut().scale(self.s, c),
        }
    }
}

/// One proof's relation: its LogUp challenges, and the template rows with
/// the LogUp rows filled in, which only the prover's kernels read (built on
/// first use).
pub struct UniformRel<'a, F> {
    c: &'a UniformCircuit<F>,
    ch: Vec<F>,
    rows: OnceLock<Vec<Vec<[Lin<F>; 3]>>>,
    /// The gather jobs ([`UniformCircuit::gather_jobs`]), built on first use
    /// and dropped after the outer rounds.
    jobs: OnceLock<Vec<GatherJob>>,
    /// The gather jobs by chunk of constraint rows (streamed rounds).
    index: OnceLock<GatherIndex<F>>,
}

/// Which gather jobs write each [`crate::kern::CHUNK`] constraint rows, and
/// the sum terms' values (the same at every instance) of the jobs with any.
struct GatherIndex<F> {
    chunks: Vec<Vec<u32>>,
    sums: HashMap<u32, F>,
}

impl<F: Scalar> UniformRel<'_, F> {
    /// Each term's factor value (`None` for 1) of a job.
    fn factor_values(&self, terms: &JobTerms<'_, F>) -> Vec<Option<F>> {
        terms
            .lin
            .iter()
            .map(|(_, f)| UniformCircuit::<F>::factor_value(&self.ch, *f))
            .collect()
    }

    /// A job's sum terms (the same value at every instance).
    fn job_sums<Z: ZRead<F> + ?Sized>(
        &self,
        terms: &JobTerms<'_, F>,
        fv: &[Option<F>],
        z: &Z,
    ) -> F {
        let c = self.c;
        let lin = &terms.lin;
        terms
            .sums
            .iter()
            .map(|&ti| match lin[ti].0.src {
                SrcView::All { array, cell } => {
                    let c0 = lin[ti].0.coef.at(0);
                    let coef = fv[ti].map_or(c0, |f| f * c0);
                    coef * (0..1usize << c.m(array))
                        .filter(|i2| c.present(array, *i2))
                        .map(|i2| z.z(c.blocks[array][cell].index(i2)))
                        .sum::<F>()
                }
                _ => unreachable!("a sum term"),
            })
            .sum()
    }

    fn jobs(&self) -> &Vec<GatherJob> {
        self.jobs.get_or_init(|| self.c.gather_jobs())
    }

    fn gather_index<Z: ZRead<F> + ?Sized>(&self, z: &Z) -> &GatherIndex<F> {
        self.index.get_or_init(|| {
            let c = self.c;
            let jobs = self.jobs();
            let bits = crate::kern::CHUNK.trailing_zeros();
            let mut chunks = vec![Vec::new(); (1usize << c.shape.sx).div_ceil(1 << bits)];
            for (gi, g) in jobs.iter().enumerate() {
                let arr = &c.arrays[g.a];
                let end = g.base + (c.counts[arr.family] << arr.rho);
                if end > g.base {
                    for chunk in &mut chunks[g.base >> bits..=((end - 1) >> bits)] {
                        chunk.push(gi as u32);
                    }
                }
            }
            let sums = jobs
                .par_iter()
                .enumerate()
                .filter_map(|(gi, g)| {
                    let terms = c.job_terms(g);
                    (!terms.sums.is_empty()).then(|| {
                        let fv = self.factor_values(&terms);
                        (gi as u32, self.job_sums(&terms, &fv, z))
                    })
                })
                .collect();
            GatherIndex { chunks, sums }
        })
    }

    /// `Az, Bz, Cz` by the circuit's gather plan.
    fn gather<Z: ZRead<F> + ?Sized>(&self, shape: &Shape, z: &Z) -> (Vec<F>, Vec<F>, Vec<F>) {
        let c = self.c;
        let jobs = self.jobs();
        let n = 1 << shape.sx;
        let mut out = [vec![F::ZERO; n], vec![F::ZERO; n], vec![F::ZERO; n]];
        // Row blocks may overlap at absent instances; every job writes only
        // its present rows, which no other job writes.
        let ptrs = [
            OutPtr(out[0].as_mut_ptr()),
            OutPtr(out[1].as_mut_ptr()),
            OutPtr(out[2].as_mut_ptr()),
        ];
        jobs.par_iter().for_each(|g| {
            let optr = ptrs[g.mat];
            let arr = &c.arrays[g.a];
            let terms = c.job_terms(g);
            let rs: Vec<u32> = (0..1u32 << arr.rho)
                .filter(|r| c.r_present(g.a, *r as usize))
                .collect();
            let fv = self.factor_values(&terms);
            // Sum terms take the same value at every instance.
            let sums = self.job_sums(&terms, &fv, z);
            // Instances in runs of p, so a large block is shared by workers.
            let count = c.counts[arr.family];
            let span = (GATHER_SPAN >> arr.rho).max(1);
            if count <= span {
                g.run(0..count, arr.rho, &rs, &terms, &fv, z, sums, optr);
            } else {
                (0..count.div_ceil(span)).into_par_iter().for_each(|i| {
                    let p0 = i * span;
                    g.run(
                        p0..(p0 + span).min(count),
                        arr.rho,
                        &rs,
                        &terms,
                        &fv,
                        z,
                        sums,
                        optr,
                    );
                });
            }
        });
        let [a, b, cc] = out;
        (a, b, cc)
    }

    fn rows(&self) -> &Vec<Vec<[Lin<F>; 3]>> {
        self.rows.get_or_init(|| self.c.instantiated_rows(&self.ch))
    }
}

impl<F: Scalar> Rel<F> for UniformRel<'_, F> {
    fn constraint_extent(&self, _shape: &Shape) -> usize {
        self.c.constraints
    }

    fn abc(&self, shape: &Shape, z: &[F]) -> (Vec<F>, Vec<F>, Vec<F>) {
        self.gather(shape, z)
    }

    fn outer_done(&mut self) {
        let _ = (self.jobs.take(), self.index.take());
    }

    fn abc_rows(
        &self,
        shape: &Shape,
        z: &crate::kern::ZView<'_, '_, F>,
    ) -> (Vec<F>, Vec<F>, Vec<F>) {
        self.gather(shape, z)
    }

    fn abc_ranges(
        &self,
        _shape: &Shape,
        z: &crate::kern::ZView<'_, '_, F>,
        ranges: &[std::ops::Range<usize>],
        mats: [bool; 3],
        out: &mut [Vec<F>; 3],
    ) -> bool {
        let c = self.c;
        let jobs = self.jobs();
        let index = self.gather_index(z);
        let bits = crate::kern::CHUNK.trailing_zeros();
        let mut offset = 0;
        for rows in ranges {
            let n = rows.end - rows.start;
            if n == 0 {
                continue;
            }
            let mut seen = HashSet::new();
            for chunk in &index.chunks[rows.start >> bits..=((rows.end - 1) >> bits)] {
                for &gi in chunk {
                    let g = &jobs[gi as usize];
                    if !mats[g.mat] || !seen.insert(gi) {
                        continue;
                    }
                    let arr = &c.arrays[g.a];
                    let terms = c.job_terms(g);
                    let fv = self.factor_values(&terms);
                    let sums = index.sums.get(&gi).copied().unwrap_or(F::ZERO);
                    g.run_range(
                        rows.clone(),
                        c.counts[arr.family],
                        arr.rho,
                        c.rfield[g.a],
                        &terms,
                        &fv,
                        z,
                        sums,
                        &mut out[g.mat][offset..offset + n],
                    );
                }
            }
            offset += n;
        }
        true
    }

    fn m_table(&self, shape: &Shape, ex: &[F], ra: F, rb: F, rc: F) -> Vec<F> {
        self.m_table_split(shape, ex, ra, rb, rc).to_full()
    }

    fn m_table_split(&self, shape: &Shape, ex: &[F], ra: F, rb: F, rc: F) -> crate::kern::Split<F> {
        self.m_table_with(shape, &FullEq(ex), ra, rb, rc)
    }

    fn m_table_split_at(
        &self,
        shape: &Shape,
        rx: &[F],
        ra: F,
        rb: F,
        rc: F,
    ) -> crate::kern::Split<F> {
        self.m_table_with(shape, &self.split_eq(shape, rx), ra, rb, rc)
    }

    /// The first round projects `M(r_x, .)` as the plans compute it and,
    /// after the challenges, computes it again folded: the dense half is
    /// never held ([`crate::kern::first_inner_streamed`]). Both passes share
    /// the equality tables, readers and block list; each builds the flat
    /// plans a group at a time.
    fn m_first_inner(
        self: Box<Self>,
        shape: &Shape,
        rx: &[F],
        rabc: [F; 3],
        basis: &crate::kern::Basis,
        z: &crate::kern::ZView<'_, '_, F>,
        challenge: &mut dyn FnMut(zeroize::Zeroizing<Vec<F>>) -> Vec<F>,
    ) -> crate::kern::FirstInner<F>
    where
        F: zeroize::Zeroize,
    {
        let readers = self.c.build_readers();
        let entries = MEntries {
            eq: self.split_eq(shape, rx),
            blocks: self.c.build_m_blocks(&readers),
            readers,
            rel: &*self,
            shape,
            rm: rabc,
        };
        crate::kern::first_inner_streamed(basis, 1 << shape.sw(), z, &entries, challenge)
    }

    fn matrix_evals(&self, shape: &Shape, rx: &[F], ry: &[F]) -> (F, F, F) {
        assert_eq!(
            (shape.sx, shape.sw()),
            (self.c.shape.sx, self.c.shape.sw()),
            "the circuit's shape"
        );
        self.c.evals(rx, ry, &self.ch)
    }

    fn nnz(&self) -> [usize; 3] {
        let c = self.c;
        let mut out = [0usize; 3];
        for (a, arr) in c.arrays.iter().enumerate() {
            let p = c.counts[arr.family];
            let rs: Vec<usize> = (0..1usize << arr.rho)
                .filter(|r| c.r_present(a, *r))
                .collect();
            for row in &self.rows()[a] {
                for (mat, lin) in row.iter().enumerate() {
                    for term in lin {
                        out[mat] += match &term.src {
                            Src::Link { map, .. } => {
                                p * rs.iter().filter(|r| map[**r].is_some()).count()
                            }
                            Src::All { array, .. } => c.instances(*array),
                            _ => p * rs.len(),
                        };
                    }
                }
            }
        }
        out
    }
}

/// `eq(r_x, .)` as the M table reads it: whole, or as a tensor of a high and
/// a low table ([`SplitEq`]).
trait EqRows<F>: Sync {
    /// `eq(r_x, row)`.
    fn at(&self, row: usize) -> F;
    /// The factor of the aligned block holding `row`, and `row`'s entry in
    /// the block's table (their product is [`EqRows::at`]).
    fn block(&self, row: usize) -> F;
    fn in_block(&self, row: usize) -> F;
}

struct FullEq<'a, F>(&'a [F]);

impl<F: Scalar> EqRows<F> for FullEq<'_, F> {
    #[inline]
    fn at(&self, row: usize) -> F {
        self.0[row]
    }
    #[inline]
    fn block(&self, _row: usize) -> F {
        F::ONE
    }
    #[inline]
    fn in_block(&self, row: usize) -> F {
        self.0[row]
    }
}

struct SplitEq<F> {
    high: Vec<F>,
    low: Vec<F>,
    bits: usize,
}

impl<F: Scalar> EqRows<F> for SplitEq<F> {
    #[inline]
    fn at(&self, row: usize) -> F {
        self.block(row) * self.in_block(row)
    }
    #[inline]
    fn block(&self, row: usize) -> F {
        self.high[row >> self.bits]
    }
    #[inline]
    fn in_block(&self, row: usize) -> F {
        self.low[row & ((1 << self.bits) - 1)]
    }
}

impl<F: Scalar> UniformRel<'_, F> {
    /// `eq(r_x, .)` as a high and a low table: eq(r_x, row) = eq(top, row's
    /// high bits) eq(rest, row's low bits), and every reader's rows lie in one
    /// aligned block of 2^m rows, so with `low` at least the largest m a
    /// reader's weight takes the high factor and its entries read the low
    /// table alone (2^low entries, not 2^sx).
    fn split_eq(&self, shape: &Shape, rx: &[F]) -> SplitEq<F> {
        let low = self
            .c
            .arrays
            .iter()
            .enumerate()
            .filter(|(a, _)| self.c.template_rows(*a) != 0)
            .map(|(a, _)| self.c.m(a))
            .max()
            .unwrap_or(0)
            .min(shape.sx);
        let (high, rest) = rx.split_at(shape.sx - low);
        crate::prof::time("i.eq", || SplitEq {
            high: crate::grid::eq_table(high),
            low: crate::grid::eq_table(rest),
            bits: low,
        })
    }

    /// `M(r_x, .)` split, from `eq(r_x, .)` as `ex` gives it.
    fn m_table_with<E: EqRows<F>>(
        &self,
        shape: &Shape,
        ex: &E,
        ra: F,
        rb: F,
        rc: F,
    ) -> crate::kern::Split<F> {
        // The readers and block plans live for this table only.
        let rd = self.c.build_readers();
        let blocks = self.c.build_m_blocks(&rd);
        let half = 1usize << shape.sw();
        let mut dense = crate::kern::zeroed::<F>(half);
        // The dense runs written: the inner round reads no other (their
        // pages stay unallocated).
        let written: Vec<std::sync::atomic::AtomicU64> =
            (0..half.div_ceil(crate::kern::SEGMENT).div_ceil(64))
                .map(|_| std::sync::atomic::AtomicU64::new(0))
                .collect();
        let sink = SplitDense {
            dense: OutPtr(dense.as_mut_ptr()),
            half,
            written: &written,
        };
        let tail = self.m_entries_with(shape, ex, [ra, rb, rc], &rd, &blocks, &sink, true);
        crate::kern::Split::with_written(
            dense,
            tail.expect("the public half"),
            written.into_iter().map(|w| w.into_inner()).collect(),
        )
    }

    /// `M(r_x, .)`'s dense half into `sink`, a sweep at a time, and with
    /// `with_tail` its public half.
    #[allow(clippy::too_many_arguments)]
    fn m_entries_with<E: EqRows<F>, S: crate::kern::Entries<F>>(
        &self,
        shape: &Shape,
        ex: &E,
        rm: [F; 3],
        rd: &Readers,
        blocks: &[MBlock],
        sink: &S,
        with_tail: bool,
    ) -> Option<Vec<F>> {
        let c = self.c;
        // The rows' terms with each term's factor value: no row is
        // instantiated per proof.
        let weight = |a: usize, j: usize, mat: usize, t: usize| -> F {
            UniformCircuit::<F>::factor_value(&self.ch, c.sym_term(a, j, mat, t).1)
                .map_or(rm[mat], |f| rm[mat] * f)
        };
        // One job per placed block, large blocks in ranges of instances; the
        // rows that read each instance come from the block's flat plan.
        const SPAN: usize = 2048;
        // The witness half is dense. The public half holds only the io
        // arrays' blocks and the constant slot (its first entry), so it ends
        // at their last index.
        let half = 1usize << shape.sw();
        let mut tail = with_tail.then(|| {
            let tail_len = blocks
                .iter()
                .filter(|b| c.is_io(b.a2))
                .flat_map(|b| {
                    let block = &c.blocks[b.a2][b.k2];
                    (0..1usize << c.m(b.a2))
                        .filter(move |i2| c.present(b.a2, *i2))
                        .map(move |i2| block.index(i2) + 1)
                })
                .fold(half + 1, usize::max)
                - half;
            vec![F::ZERO; tail_len]
        });
        // Consecutive blocks in groups of about M_PLAN_GROUP plan bytes: each
        // group's plans are built, written out and dropped before the next.
        let mut groups: Vec<std::ops::Range<usize>> = Vec::new();
        let (mut first, mut bytes) = (0, 0);
        let group = m_plan_group();
        for (i, b) in blocks.iter().enumerate() {
            if i > first && bytes + b.bytes > group {
                groups.push(first..i);
                (first, bytes) = (i, 0);
            }
            bytes += b.bytes;
        }
        if first < blocks.len() {
            groups.push(first..blocks.len());
        }
        // The folded pass keeps the lowest corner from the projection and
        // never asks for public IO. Skip constructing plans for whole blocks
        // outside its sweeps. Block.offset is a sum of independent bit
        // contributions, so 0 and all-ones bound its image even if the
        // placement is not monotone.
        let dense_range = (0..sink.sweeps())
            .map(|s| sink.sweep(s))
            .filter(|r| !r.is_empty())
            .reduce(|a, b| a.start.min(b.start)..a.end.max(b.end));
        for group in groups {
            let plans: Vec<MPlan<'_, F>> = blocks[group]
                .par_iter()
                .filter(|b| {
                    if c.is_io(b.a2) {
                        return with_tail;
                    }
                    let block = &c.blocks[b.a2][b.k2];
                    dense_range.as_ref().is_some_and(|range| {
                        block.base < range.end && block.index((1 << c.m(b.a2)) - 1) >= range.start
                    })
                })
                .map(|b| c.m_plan(rd, b.a2, b.k2))
                .collect();
            // Each reader's matrix challenge times its factor's value, and
            // each block's sum rows (the same weight at every instance).
            // (Its rows lie in one aligned block: the block's equality factor
            // joins the weight.)
            let weights: Vec<Vec<F>> = plans
                .iter()
                .map(|plan| {
                    plan.readers
                        .iter()
                        .map(|r| {
                            let (a, j, mat, t) = r.term.at();
                            weight(a, j, mat, t) * ex.block(r.base)
                        })
                        .collect()
                })
                .collect();
            let alls: Vec<F> = plans
                .iter()
                .map(|plan| {
                    rd.all_readers[plan.a2][plan.k2]
                        .iter()
                        .map(|r| {
                            let (a, j, mat, t) = r.at();
                            ex.at(c.row_base[a][j])
                                * weight(a, j, mat, t)
                                * c.sym_term(a, j, mat, t).0.coef.at(0)
                        })
                        .sum()
                })
                .collect();
            let jobs: Vec<(usize, usize)> = plans
                .iter()
                .enumerate()
                .flat_map(|(b, plan)| {
                    (0..(1usize << c.m(plan.a2)).div_ceil(SPAN)).map(move |s| (b, s * SPAN))
                })
                .collect();
            // A job's present instances at positions in `range`.
            let write_job = |&(b, start): &(usize, usize),
                             range: &std::ops::Range<usize>,
                             put: &mut dyn FnMut(usize, F)| {
                let (plan, weights) = (&plans[b], &weights[b]);
                let (a2, k2) = (plan.a2, plan.k2);
                let rho2 = c.arrays[a2].rho;
                let block = &c.blocks[a2][k2];
                let end = (start + SPAN).min(1usize << c.m(a2));
                // An aligned block's index grows with its instance (lo <= hi):
                // a job wholly outside `range` is skipped.
                if block.lo <= block.hi
                    && (block.index(end - 1) < range.start || block.index(start) >= range.end)
                {
                    return;
                }
                for i2 in start..end {
                    let pos = block.index(i2);
                    if !range.contains(&pos) || !c.present(a2, i2) {
                        continue;
                    }
                    let (p, r2) = (i2 >> rho2, i2 & ((1 << rho2) - 1));
                    let mut acc = alls[b];
                    let entries =
                        &plan.entries[plan.offsets[r2] as usize..plan.offsets[r2 + 1] as usize];
                    let mut at = 0;
                    while at < entries.len() {
                        // One reader's rows: their sum, then one product
                        // by the reader's weight.
                        let ri = entries[at].reader;
                        let reader = &plan.readers[ri as usize];
                        let mut sum = F::ZERO;
                        while at < entries.len() && entries[at].reader == ri {
                            let MEntry { kind, r, .. } = entries[at];
                            let row = reader.base + r as usize;
                            let e = match reader.all_p {
                                None => ex.in_block(row + (p << reader.rho)),
                                Some(count) => (0..count)
                                    .map(|pp| ex.in_block(row + (pp << reader.rho)))
                                    .sum(),
                            };
                            match kind {
                                MCoef::Add => sum += e,
                                MCoef::Subtract => sum -= e,
                                MCoef::Multiply => sum += reader.coef.at(r as usize) * e,
                            }
                            at += 1;
                        }
                        acc += weights[ri as usize] * sum;
                    }
                    put(pos, acc);
                }
            };
            // Each plan owns a distinct placed cell block and jobs partition
            // that block's instances: a sweep's positions are distinct.
            for s in 0..sink.sweeps() {
                let range = sink.sweep(s);
                jobs.par_iter()
                    .filter(|(b, _)| !c.is_io(plans[*b].a2))
                    .fold(
                        || sink.local(),
                        |mut local, job| {
                            write_job(job, &range, &mut |pos, acc| sink.put(&mut local, pos, acc));
                            local
                        },
                    )
                    .for_each(|local| sink.absorb(local));
            }
            // Public-IO jobs run serially because separate arrays can name
            // the same IO slots. The constant slot is updated only after all
            // jobs have finished.
            if let Some(tail) = tail.as_mut() {
                for job in jobs.iter().filter(|(b, _)| c.is_io(plans[*b].a2)) {
                    write_job(job, &(0..usize::MAX), &mut |pos, acc| {
                        assert!(
                            pos >= half && pos - half < tail.len(),
                            "public M entry past its tail"
                        );
                        tail[pos - half] = acc;
                    });
                }
            }
        }
        let mut tail = tail?;
        let one: F = rd
            .one_readers
            .par_iter()
            .map(|r| {
                let (a, j, mat, t) = r.at();
                let rmask = (1 << c.arrays[a].rho) - 1;
                let base = c.row_base[a][j];
                let coef = c.sym_term(a, j, mat, t).0.coef;
                (0..1usize << c.m(a))
                    .filter(|i| c.present(a, *i))
                    .map(|i| ex.at(base + i) * coef.at(i & rmask))
                    .sum::<F>()
                    * weight(a, j, mat, t)
            })
            .sum();
        // The constant slot opens the public half.
        tail[0] += one;
        Some(tail)
    }
}

/// `M(r_x, .)` as the uniform relation's streamed first round computes it.
struct MEntries<'r, 'c, F: Scalar> {
    rel: &'r UniformRel<'c, F>,
    shape: &'r Shape,
    eq: SplitEq<F>,
    rm: [F; 3],
    readers: Readers,
    blocks: Vec<MBlock>,
}

// SAFETY: `m_entries_with` emits each dense position once per sweep (each
// plan owns a distinct placed cell block, jobs partition its instances) and
// only the positions in the sweep's range.
unsafe impl<F: Scalar> crate::kern::Generate<F> for MEntries<'_, '_, F> {
    fn run<S: crate::kern::Entries<F>>(&self, sink: &S, tail: bool) -> Option<Vec<F>> {
        self.rel.m_entries_with(
            self.shape,
            &self.eq,
            self.rm,
            &self.readers,
            &self.blocks,
            sink,
            tail,
        )
    }
}

// The prover's witness hooks, on a slice or on the prover's rows.
impl<F: Scalar> UniformCircuit<F> {
    fn randomize_masks_in<W: Cells<F> + ?Sized>(&self, w: &mut W, rng: &mut SpikeRng) {
        assert!(
            self.verifier_only.is_none(),
            "an imported public program has no prover witness"
        );
        for &(array, cells, instance) in &self.product_masks {
            let a = rng.scalar();
            let b = rng.scalar();
            for (cell, value) in cells.into_iter().zip([a, b, a * b]) {
                w.set_cell(self.cell_index(array, cell, instance), value);
            }
        }
    }

    fn fill_second_phase<W: Cells<F> + ?Sized>(&self, ch: &[F], w: &mut W) {
        if self.logup() {
            assert!(
                self.verifier_only.is_none(),
                "an imported public program cannot fill private witnesses"
            );
            self.fill_helpers(ch, w);
            if let Some(fill) = &self.ch_fill {
                for (a, k, i, v) in fill(ch) {
                    w.set_cell(self.cell_index(a, k, i), v);
                }
            }
        }
    }

    fn rel(&self, ch: &[F]) -> Box<dyn Rel<F> + '_> {
        Box::new(UniformRel {
            c: self,
            ch: ch.to_vec(),
            rows: OnceLock::new(),
            jobs: OnceLock::new(),
            index: OnceLock::new(),
        })
    }

    fn late_values_in<W: Cells<F> + ?Sized>(&self, w: &W) -> Vec<F> {
        self.late_io
            .iter()
            .map(|&(_, a, k, i)| w.cell(self.cell_index(a, k, i)))
            .collect()
    }

    fn fill_link_in<W: Cells<F> + ?Sized>(&self, rho: &[u8; 32], w: &mut W) {
        if let Some(fill) = &self.link_fill {
            for (a, k, i, v) in fill(rho) {
                w.set_cell(self.cell_index(a, k, i), v);
            }
        }
        self.recount_link_tables(w);
    }

    fn binding_r_in<W: Cells<F> + ?Sized>(&self, w: &W) -> Option<[u8; 32]> {
        use num_bigint::BigUint;
        let (cells, bits) = self.link_binding.as_ref()?;
        let mut r = BigUint::default();
        for (j, &(a, k, i)) in cells.iter().enumerate() {
            let v = w.cell(self.cell_index(a, k, i));
            r += BigUint::from_bytes_le(v.to_repr().as_ref()) << (*bits as usize * j);
        }
        let bytes = r.to_bytes_le();
        // A value past 32 bytes is no word: it never equals the link's R.
        let mut word = [0xff_u8; 32];
        if bytes.len() <= 32 {
            word = [0_u8; 32];
            word[..bytes.len()].copy_from_slice(&bytes);
        }
        Some(word)
    }
}

impl<F: Scalar> Circuit<F> for UniformCircuit<F> {
    fn randomize_masks(&self, w: &mut [F], rng: &mut SpikeRng) {
        self.randomize_masks_in(w, rng);
    }
    fn randomize_masks_rows(&self, w: &mut crate::kern::Rows<'_, F>, rng: &mut SpikeRng) {
        self.randomize_masks_in(w, rng);
    }

    fn phase2_challenges(&self) -> usize {
        if self.logup() { 2 } else { 0 }
    }
    fn instantiate<'a>(
        &'a self,
        _shape: &Shape,
        ch: &[F],
        w: Option<&mut [F]>,
    ) -> Box<dyn Rel<F> + 'a> {
        if let Some(w) = w {
            self.fill_second_phase(ch, w);
        }
        self.rel(ch)
    }
    fn instantiate_rows<'a>(
        &'a self,
        _shape: &Shape,
        ch: &[F],
        w: &mut crate::kern::Rows<'_, F>,
    ) -> Box<dyn Rel<F> + 'a> {
        self.fill_second_phase(ch, w);
        self.rel(ch)
    }
    fn row_bounds(&self, _shape: &Shape) -> Option<Vec<usize>> {
        Some(self.bounds.clone())
    }
    fn row_presence(&self) -> Option<&[u64]> {
        (self.verifier_only.is_none() && self.shape.cols() >= 64 && !self.presence.is_empty())
            .then_some(self.presence.as_slice())
    }
    fn phase1_rows(&self, _shape: &Shape) -> usize {
        self.p1_rows
    }
    fn fixed_rows(&self, _shape: &Shape) -> usize {
        self.fixed_rows
    }
    fn fixed_values(&self, _shape: &Shape) -> Vec<F> {
        self.fixed_values.expanded()
    }
    fn fixed_row(&self, shape: &Shape, k: usize) -> Vec<F> {
        let cols = shape.cols();
        let start = k * cols;
        let mut row = self.fixed_values.nonzero_prefix(start..start + cols);
        row.resize(cols, F::ZERO);
        row
    }
    fn fixed_commitment_prefix(&self, shape: &Shape, k: usize) -> Vec<F> {
        let start = k * shape.cols();
        self.fixed_values
            .nonzero_prefix(start..start + shape.active_cols())
    }
    fn wallet_rows(&self) -> usize {
        self.wallet_rows
    }
    fn wallet_io(&self) -> Option<usize> {
        self.wallet_io
    }
    fn late_slots(&self) -> Vec<usize> {
        self.late_io.iter().map(|x| x.0).collect()
    }
    fn late_values(&self, w: &[F]) -> Vec<F> {
        self.late_values_in(w)
    }
    fn late_values_rows(&self, w: &crate::kern::Rows<'_, F>) -> Vec<F> {
        self.late_values_in(w)
    }
    fn link_rows(&self, _shape: &Shape) -> usize {
        self.pl_rows
    }
    fn link_io(&self, rho: &[u8; 32], r: &[u8; 32]) -> Vec<(usize, F)> {
        match &self.link_io_values {
            None => Vec::new(),
            Some(values) => {
                let v = values(rho, r);
                assert_eq!(v.len(), self.link_io.len(), "a value per link io array");
                self.link_io.iter().map(|&(_, slot)| slot).zip(v).collect()
            }
        }
    }
    fn fill_link(&self, rho: &[u8; 32], w: &mut [F]) {
        self.fill_link_in(rho, w);
    }
    fn fill_link_rows(&self, rho: &[u8; 32], w: &mut crate::kern::Rows<'_, F>) {
        self.fill_link_in(rho, w);
    }
    fn memory_note(&self) -> String {
        let a = self.proving_memory_accounting();
        let p = self.phase_memory_accounting();
        let mb = |b: u64| b as f64 / 1e6;
        let parts = self.construction_breakdown();
        format!(
            "constraint extent {} of {}; accounted peak {:.0} MB = retained {:.0} + phase {:.0} (construction {:.0} [private values {:.0}, fixed values {:.0}, templates {:.0}, fixed tail {:.0}], symbolic {:.0}, gather {:.0}, readers {:.0}, m plans {:.0}, tape {:.0}); phases MB: preparation {:.0}, phase1 {:.0}, outer {:.0}, matrix {:.0}, inner {:.0}, opening {:.0}",
            self.constraints,
            1usize << self.shape.sx,
            mb(a.accounted_peak_bytes),
            mb(a.retained_bytes),
            mb(a.additional_peak_bytes),
            mb(a.construction_bytes),
            mb(parts[0]),
            mb(parts[1]),
            mb(parts[2]),
            mb(parts[3]),
            mb(a.symbolic_bytes),
            mb(a.gather_bytes),
            mb(a.readers_bytes),
            mb(a.m_plan_bytes),
            mb(a.matrix_program_bytes),
            mb(p.preparation_bytes),
            mb(p.phase1_bytes),
            mb(p.outer_bytes),
            mb(p.matrix_bytes),
            mb(p.inner_bytes),
            mb(p.opening_bytes),
        )
    }
    fn binding_r(&self, w: &[F]) -> Option<[u8; 32]> {
        self.binding_r_in(w)
    }
    fn binding_r_rows(&self, w: &crate::kern::Rows<'_, F>) -> Option<[u8; 32]> {
        self.binding_r_in(w)
    }
}

// ---------------------------------------------------------------------------
// Template building: linear combinations over sources, coefficients per r.

pub(crate) fn compact<F: Field>(mut lin: Lin<F>) -> Lin<F> {
    let nonzero = |t: &Term<F>| t.coef.iter().any(|c| !c.is_zero_vartime());
    if lin.len() <= 1 {
        lin.retain(nonzero);
        return lin;
    }
    let small = lin.len() <= 8;
    let mut index = HashMap::new();
    let mut used = 0;
    for read in 0..lin.len() {
        let (prefix, tail) = lin.split_at_mut(read);
        let term = &tail[0];
        let prior = if small {
            prefix[..used].iter().position(|t| t.src == term.src)
        } else {
            index.get(&term.src).copied()
        };
        if let Some(k) = prior {
            for (a, b) in prefix[k].coef.iter_mut().zip(term.coef.iter()) {
                *a += b;
            }
        } else {
            if !small {
                index.insert(term.src.clone(), used);
            }
            lin.swap(used, read);
            used += 1;
        }
    }
    lin.truncate(used);
    lin.retain(nonzero);
    lin
}

pub(crate) fn plus<F: Field>(a: &Lin<F>, b: &Lin<F>) -> Lin<F> {
    compact(a.iter().chain(b).cloned().collect())
}

pub(crate) fn scaled<F: Field>(a: &Lin<F>, s: F) -> Lin<F> {
    if s.is_zero_vartime() {
        return vec![];
    }
    if same_public(s, F::ONE) {
        return compact(a.clone());
    }
    if same_public(s, -F::ONE) {
        return compact(
            a.iter()
                .map(|t| Term {
                    src: t.src.clone(),
                    coef: t.coef.iter().map(|c| -*c).collect(),
                })
                .collect(),
        );
    }
    compact(
        a.iter()
            .map(|t| Term {
                src: t.src.clone(),
                coef: t.coef.iter().map(|c| *c * s).collect(),
            })
            .collect(),
    )
}

pub(crate) fn own<F: Field>(k: usize, n: usize) -> Lin<F> {
    vec![Term {
        src: Src::Own(k),
        coef: vec![F::ONE; n].into(),
    }]
}

pub(crate) fn constant<F: Field>(values: Vec<F>) -> Lin<F> {
    vec![Term {
        src: Src::One,
        coef: values.into(),
    }]
}

pub(crate) fn link<F: Field>(
    array: usize,
    cell: usize,
    map: Vec<Option<usize>>,
    coef: F,
) -> Lin<F> {
    let n = map.len();
    vec![Term {
        src: Src::Link { array, cell, map },
        coef: vec![coef; n].into(),
    }]
}

/// Array indices of the RP57 encoding.
pub const RP_INPUT: usize = 0;
pub const RP_FULL: usize = 1;
pub const RP_PART1: usize = 2;
pub const RP_PART7: usize = 3;
pub const RP_MASK: usize = 4;

/// `2^log` RP57 permutations as round arrays, on random inputs:
///
/// - INPUT (p): the three input lanes (free cells here; copy lookups later);
/// - FULL (p, f), f < 8: full rounds 0-3 and 61-64, three x^5 boxes (9 rows);
/// - PART1 (p): partial round 4, materialising its output state (6 rows);
/// - PART7 (p, b), b < 8: partial rounds 5 + 7b .. 11 + 7b, lanes 1-2 kept as
///   linear combinations inside the block, the state materialised at its end
///   (24 rows);
/// - MASK: the two random product gates that hide v_A, v_B, v_C.
///
/// Rounds link by maps on r; round constants are per-r coefficients.
pub fn rp57<F: Scalar + PoseidonField>(
    log: usize,
    seed: &[u8],
) -> (Vec<Array<F>>, Vec<usize>, Vec<[F; 3]>) {
    let mut rng = SpikeRng::new(seed);
    let inputs: Vec<[F; 3]> = (0..1usize << log)
        .map(|_| std::array::from_fn(|_| rng.scalar()))
        .collect();
    rp57_with(log, &inputs, &mut rng)
}

/// [`rp57`] on given inputs (`inputs.len() <= 2^log` permutations; the rest
/// of the p range is absent), the mask gates drawn from `rng`.
pub fn rp57_with<F: Scalar + PoseidonField>(
    log: usize,
    inputs: &[[F; 3]],
    rng: &mut SpikeRng,
) -> (Vec<Array<F>>, Vec<usize>, Vec<[F; 3]>) {
    let params = F::rp57();
    let rc = params.round_constants();
    let mds = params.mds();
    let n = 1usize << log;
    assert!(inputs.len() <= n, "permutations fit 2^log");
    let full_round = |f: usize| if f < 4 { f } else { 57 + f };
    let pow5 = |x: F| {
        let x2 = x.square();
        let x4 = x2.square();
        (x2, x4, x4 * x)
    };
    let mix = |u: [F; 3]| -> [F; 3] {
        std::array::from_fn(|k| mds[k][0] * u[0] + mds[k][1] * u[1] + mds[k][2] * u[2])
    };
    // Witness: every round's values, natively.
    let mut input = vec![vec![F::ZERO; n]; 3];
    let mut full = vec![vec![F::ZERO; n * 8]; 9];
    let mut part1 = vec![vec![F::ZERO; n]; 6];
    let mut part7 = vec![vec![F::ZERO; n * 8]; 24];
    let mut outputs = Vec::with_capacity(n);
    let full_rounds = |s: &mut [F; 3], cells: &mut [Vec<F>], at: usize, round: usize| {
        let mut x5 = [F::ZERO; 3];
        for j in 0..3 {
            let (x2, x4, x5j) = pow5(s[j] + rc[round][j]);
            cells[3 * j][at] = x2;
            cells[3 * j + 1][at] = x4;
            cells[3 * j + 2][at] = x5j;
            x5[j] = x5j;
        }
        *s = mix(x5);
    };
    for (p, start) in inputs.iter().enumerate() {
        let start = *start;
        let mut s = start;
        for k in 0..3 {
            input[k][p] = s[k];
        }
        for f in 0..4 {
            full_rounds(&mut s, &mut full, p * 8 + f, full_round(f));
        }
        let (x2, x4, x5) = pow5(s[0] + rc[4][0]);
        s = mix([x5, s[1] + rc[4][1], s[2] + rc[4][2]]);
        for (k, v) in [x2, x4, x5, s[0], s[1], s[2]].into_iter().enumerate() {
            part1[k][p] = v;
        }
        for b in 0..8 {
            for t in 0..7 {
                let round = 5 + 7 * b + t;
                let (x2, x4, x5) = pow5(s[0] + rc[round][0]);
                part7[3 * t][p * 8 + b] = x2;
                part7[3 * t + 1][p * 8 + b] = x4;
                part7[3 * t + 2][p * 8 + b] = x5;
                s = mix([x5, s[1] + rc[round][1], s[2] + rc[round][2]]);
            }
            for k in 0..3 {
                part7[21 + k][p * 8 + b] = s[k];
            }
        }
        for f in 4..8 {
            full_rounds(&mut s, &mut full, p * 8 + f, full_round(f));
        }
        let mut check = start;
        permute_with(&mut check, params);
        assert_eq!(check, s, "round arrays reproduce the permutation");
        outputs.push(s);
    }
    // Templates.
    let one8 = || constant::<F>(vec![F::ONE; 8]);
    let full_rows: Vec<[Lin<F>; 3]> = (0..3)
        .flat_map(|j| {
            let mut t: Lin<F> = Vec::new();
            for k in 0..3 {
                let map = (0..8)
                    .map(|f| if f == 0 || f == 4 { None } else { Some(f - 1) })
                    .collect();
                t = plus(&t, &link(RP_FULL, 3 * k + 2, map, mds[j][k]));
            }
            t = plus(
                &t,
                &link(
                    RP_PART7,
                    21 + j,
                    (0..8)
                        .map(|f| if f == 4 { Some(7) } else { None })
                        .collect(),
                    F::ONE,
                ),
            );
            t = plus(
                &t,
                &link(
                    RP_INPUT,
                    j,
                    (0..8)
                        .map(|f| if f == 0 { Some(0) } else { None })
                        .collect(),
                    F::ONE,
                ),
            );
            t = plus(
                &t,
                &constant((0..8).map(|f| rc[full_round(f)][j]).collect()),
            );
            [
                [t.clone(), t.clone(), own(3 * j, 8)],
                [own(3 * j, 8), own(3 * j, 8), own(3 * j + 1, 8)],
                [own(3 * j + 1, 8), t, own(3 * j + 2, 8)],
            ]
        })
        .collect();
    let mut part1_rows: Vec<[Lin<F>; 3]> = Vec::new();
    {
        let s_in: Vec<Lin<F>> = (0..3)
            .map(|k| {
                (0..3).fold(Vec::new(), |acc, l| {
                    plus(&acc, &link(RP_FULL, 3 * l + 2, vec![Some(3)], mds[k][l]))
                })
            })
            .collect();
        let t0 = plus(&s_in[0], &constant(vec![rc[4][0]]));
        part1_rows.push([t0.clone(), t0.clone(), own(0, 1)]);
        part1_rows.push([own(0, 1), own(0, 1), own(1, 1)]);
        part1_rows.push([own(1, 1), t0, own(2, 1)]);
        let u1 = plus(&s_in[1], &constant(vec![rc[4][1]]));
        let u2 = plus(&s_in[2], &constant(vec![rc[4][2]]));
        for k in 0..3 {
            let out = plus(
                &plus(&scaled(&own(2, 1), mds[k][0]), &scaled(&u1, mds[k][1])),
                &scaled(&u2, mds[k][2]),
            );
            part1_rows.push([
                plus(&out, &scaled(&own(3 + k, 1), -F::ONE)),
                constant(vec![F::ONE]),
                Vec::new(),
            ]);
        }
    }
    let mut part7_rows: Vec<[Lin<F>; 3]> = Vec::new();
    {
        let mut s: Vec<Lin<F>> = (0..3)
            .map(|k| {
                plus(
                    &link(
                        RP_PART1,
                        3 + k,
                        (0..8)
                            .map(|b| if b == 0 { Some(0) } else { None })
                            .collect(),
                        F::ONE,
                    ),
                    &link(
                        RP_PART7,
                        21 + k,
                        (0..8)
                            .map(|b| if b == 0 { None } else { Some(b - 1) })
                            .collect(),
                        F::ONE,
                    ),
                )
            })
            .collect();
        for t in 0..7 {
            let rcv = |j: usize| constant::<F>((0..8).map(|b| rc[5 + 7 * b + t][j]).collect());
            let t0 = plus(&s[0], &rcv(0));
            part7_rows.push([t0.clone(), t0.clone(), own(3 * t, 8)]);
            part7_rows.push([own(3 * t, 8), own(3 * t, 8), own(3 * t + 1, 8)]);
            part7_rows.push([own(3 * t + 1, 8), t0, own(3 * t + 2, 8)]);
            let u1 = plus(&s[1], &rcv(1));
            let u2 = plus(&s[2], &rcv(2));
            s = (0..3)
                .map(|k| {
                    plus(
                        &plus(
                            &scaled(&own(3 * t + 2, 8), mds[k][0]),
                            &scaled(&u1, mds[k][1]),
                        ),
                        &scaled(&u2, mds[k][2]),
                    )
                })
                .collect();
        }
        for k in 0..3 {
            part7_rows.push([
                plus(&s[k], &scaled(&own(21 + k, 8), -F::ONE)),
                one8(),
                Vec::new(),
            ]);
        }
    }
    let mask_vals: [Vec<F>; 3] = {
        let a: Vec<F> = (0..2).map(|_| rng.scalar()).collect();
        let b: Vec<F> = (0..2).map(|_| rng.scalar()).collect();
        let c = a.iter().zip(&b).map(|(x, y)| *x * y).collect();
        [a, b, c]
    };
    let arrays = vec![
        Array {
            name: "input",
            family: 0,
            rho: 0,
            r_count: 1,
            fixed: false,
            lookups: Vec::new(),
            widths: vec![255; 3],
            rows: Vec::new(),
            values: input,
        },
        Array {
            name: "full round",
            family: 0,
            rho: 3,
            r_count: 8,
            fixed: false,
            lookups: Vec::new(),
            widths: vec![255; 9],
            rows: full_rows,
            values: full,
        },
        Array {
            name: "partial round 4",
            family: 0,
            rho: 0,
            r_count: 1,
            fixed: false,
            lookups: Vec::new(),
            widths: vec![255; 6],
            rows: part1_rows,
            values: part1,
        },
        Array {
            name: "7 partial rounds",
            family: 0,
            rho: 3,
            r_count: 8,
            fixed: false,
            lookups: Vec::new(),
            widths: vec![255; 24],
            rows: part7_rows,
            values: part7,
        },
        Array {
            name: "mask",
            family: 1,
            rho: 0,
            r_count: 1,
            fixed: false,
            lookups: Vec::new(),
            widths: vec![255; 3],
            rows: vec![[own(0, 1), own(1, 1), own(2, 1)]],
            values: mask_vals.to_vec(),
        },
    ];
    (arrays, vec![log, 1], outputs)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::grid::eq_table;
    use iroha_pasta::Eq as Vesta;

    type Fv = <Vesta as iroha_pasta::PastaCurve>::ScalarExt;

    #[test]
    fn folded_stripes_match_direct_masks_and_every_successful_row_limit() {
        let present = [
            vec![],
            vec![0, 1, 3, 127, 128, 255, 256, 511],
            (0..512).collect(),
        ];
        let claims_by_array: Vec<_> = present.iter().map(|rows| claims(rows, 9, 2, 7)).collect();
        for (rows, levels) in present.iter().zip(&claims_by_array) {
            assert_eq!(levels.len(), 8);
            for (g, claim) in levels.iter().enumerate() {
                let mut direct = BTreeMap::new();
                for i in rows {
                    let stripe = i >> 2;
                    *direct.entry(stripe >> g).or_insert(0u128) |= 1u128 << (stripe % (1 << g));
                }
                assert_eq!(*claim, direct.into_iter().collect::<Claim>());
            }
        }

        // Exercise sparse and full blocks, shared small stripes and class
        // changes. Compare every successful tighter limit with the full one.
        let sizes = [
            (1, 0, 9, 11, 1),
            (2, 0, 9, 11, 1),
            (1, 1, 9, 11, 1),
            (0, 0, 1, 64, 2),
            (0, 1, 1, 64, 2),
        ];
        let layout = |limit| {
            let mut rows = Rows::default();
            let mut blocks = vec![
                vec![
                    Block {
                        base: 0,
                        lo: 0,
                        hi: 0
                    };
                    2
                ];
                3
            ];
            let ends = place(
                &sizes,
                &claims_by_array,
                0,
                (limit, 32),
                7,
                112,
                2,
                &mut rows,
                &mut blocks,
            )?;
            let addresses: Vec<_> = sizes
                .iter()
                .map(|&(a, k, _, _, _)| {
                    let b = &blocks[a][k];
                    (b.base, b.lo, b.hi)
                })
                .collect();
            Some((ends, rows.occ, rows.bounds, addresses))
        };
        let full = layout(32).expect("fixture fits");
        let (occupied_end, _) = full.0;
        assert!(occupied_end < 32);
        for limit in 0..=32 {
            assert_eq!(
                layout(limit).as_ref(),
                (limit >= occupied_end).then_some(&full)
            );
        }
    }

    #[test]
    fn constraint_placement_matches_first_fit_across_gaps_and_word_boundaries() {
        // The reference restarts at the first available row for every block.
        // Equal-sized arrays can occupy each other's holes in stable order.
        let bits = [2, 7, 7, 6, 1, 7, 0, 3];
        let counts = [4, 11, 7, 4, 5, 3, 12, 0];
        for mask in 0u32..256 {
            let present = [
                vec![0, 2],
                (0..128).filter(|i| mask & (1 << (i % 8)) != 0).collect(),
                vec![0, 63, 64, 127],
                (0..64).collect(),
                vec![],
                vec![1, 65],
                vec![0],
                vec![3],
            ];
            let mut occupied = std::collections::BTreeSet::new();
            let mut reference = vec![Vec::new(); counts.len()];
            let mut extent = 1;
            let mut order: Vec<_> = (0..counts.len()).collect();
            order.sort_by_key(|&a| std::cmp::Reverse(bits[a]));
            for a in order {
                let size = 1usize << bits[a];
                for _ in 0..counts[a] {
                    let first = (0..).find(|i| !occupied.contains(i)).unwrap();
                    let mut base = first / size * size;
                    while present[a].iter().any(|i| occupied.contains(&(base + i))) {
                        base += size;
                    }
                    occupied.extend(present[a].iter().map(|i| base + i));
                    reference[a].push(base);
                    extent = extent.max(base + present[a].last().map_or(0, |i| i + 1));
                }
            }
            assert_eq!(
                place_constraints(&bits, &counts, &present),
                (reference, extent)
            );
        }
    }

    #[test]
    fn block_prefix_masks_match_witness_bit_positions() {
        let width = usize::BITS as usize;
        assert_eq!(low_bits(width), usize::MAX);
        assert_eq!(low_bits(0), 0);
        for (lo, hi, m) in [(0, width - 1, 1), (3, 3, 6), (2, 8, 7), (7, 0, 7)] {
            let block = Block { base: 0, lo, hi };
            for target in 0..(1 << m) {
                for first in 0..=m {
                    let positions: Vec<_> = (first..m).map(|t| block.wbit(t)).collect();
                    let ones = (first..m)
                        .filter(|&t| target & (1 << t) != 0)
                        .fold(0usize, |mask, t| mask | (1 << block.wbit(t)));
                    let logical = low_bits(m) & !low_bits(first);
                    assert_eq!(
                        block.offset(logical),
                        positions.iter().fold(0, |mask, pos| mask | (1 << pos))
                    );
                    assert_eq!(block.offset(target & logical), ones);
                }
            }
        }
    }

    #[test]
    fn complete_prefix_lookup_preserves_emitted_slots_and_digest() {
        let width = usize::BITS as usize;
        let top = 1usize << (width - 1);
        let expected = RefCell::new(Builder::<Fv>::new(width));
        let actual = RefCell::new(Builder::<Fv>::new(width));
        let mut memo = Memo::default();
        let expected_root = V::lift(&expected, Fv::ONE);
        let actual_root = V::lift(&actual, Fv::ONE);
        let mut outputs = [expected_root.s; 3];
        // The reference constructs every ordered product from its root. The
        // builder interns each identical multiplication and subtraction.
        for (i, (positions, bits)) in [
            (0, usize::MAX),
            (0b101101, 0b101001),
            (0b101100, 0b101000),
            (0b101101, 0b111011),
            (0b101101, 0),
            (top | 0b101101, top),
            (usize::MAX, usize::MAX),
            (usize::MAX, 0),
            (0b101101, 0b101001),
        ]
        .into_iter()
        .enumerate()
        {
            let mut slow = expected_root;
            for pos in (0..width).rev().filter(|&pos| positions & (1 << pos) != 0) {
                let high = slow
                    * V {
                        t: &expected,
                        s: pos as Slot,
                    };
                slow = if bits & (1 << pos) != 0 {
                    high
                } else {
                    slow - high
                };
            }
            let fast = memo.product(positions, bits, actual_root, &|pos| V {
                t: &actual,
                s: pos as Slot,
            });
            assert_eq!(slow.s, fast.s);
            outputs[i % 3] = fast.s;
        }
        let expected = expected.into_inner();
        let actual = actual.into_inner();
        assert_eq!(expected.ops, actual.ops);
        assert_eq!(expected.pool, actual.pool);
        let digest = |builder: &Builder<Fv>| {
            let mut hash = blake3::Hasher::new();
            builder.hash_into(&mut hash, outputs);
            hash.finalize()
        };
        assert_eq!(digest(&expected), digest(&actual));
    }

    #[test]
    fn compact_and_scale_preserve_first_source_order_and_cancellation() {
        for cells in [3usize, 10] {
            let mut terms = Vec::new();
            for cell in 0..cells {
                let word = Fv::from(cell as u64 + 1);
                terms.push(Term {
                    src: Src::Own(cell),
                    coef: vec![word, -word].into(),
                });
                terms.push(Term {
                    src: Src::One,
                    coef: vec![Fv::ONE, Fv::ZERO].into(),
                });
            }
            terms.push(Term {
                src: Src::Own(0),
                coef: vec![-Fv::ONE, Fv::ONE].into(),
            });
            assert!(scaled(&terms, Fv::ZERO).is_empty());
            for scale in [Fv::ONE, -Fv::ONE, Fv::from(3)] {
                let sum = scaled(&terms, scale);
                assert_eq!(sum.len(), cells);
                assert_eq!(sum[0].src, Src::One);
                assert_eq!(
                    &sum[0].coef[..],
                    &[Fv::from(cells as u64) * scale, Fv::ZERO]
                );
                for (cell, t) in sum.iter().enumerate().skip(1) {
                    let word = Fv::from(cell as u64 + 1) * scale;
                    assert_eq!(t.src, Src::Own(cell));
                    assert_eq!(&t.coef[..], &[word, -word]);
                }
            }
        }
    }

    /// The builder's real pattern: each cell's unit range lookup is followed by
    /// a shifted lookup of the same cell, which stays with its array. Grouping
    /// drops every other lookup; the kept ones keep their order and read their
    /// moved cells through the chunk array.
    #[test]
    fn chunk_arrays_keeps_interleaved_ungrouped_lookups_in_order() {
        let (n, cells) = (2usize, 6usize);
        let mut lookups = Vec::new();
        for c in 0..cells {
            lookups.push((7u32, vec![own::<Fv>(c, n)]));
            lookups.push((
                7u32,
                vec![vec![Term {
                    src: Src::Own(c),
                    coef: vec![Fv::from(2u64); n].into(),
                }]],
            ));
        }
        let mut arrays = vec![Array {
            name: "interleaved range lookups",
            family: 0,
            rho: 1,
            r_count: n,
            fixed: false,
            lookups,
            widths: vec![16; cells],
            rows: vec![],
            values: vec![vec![Fv::from(0u64); n]; cells],
        }];
        let mut rfield = vec![(1, n, 1)];
        let mut moved = vec![vec![None; cells]];
        let mut challenge = ChallengeRows::default();
        chunk_arrays(
            &mut arrays,
            &mut Sealed(None),
            &mut rfield,
            &mut moved,
            &mut challenge,
        );
        assert_eq!(arrays.len(), 2);
        assert_eq!(arrays[1].r_count, cells);
        assert_eq!(arrays[1].lookups.len(), 1);
        assert_eq!(arrays[0].lookups.len(), cells);
        for (j, (tid, tuple)) in arrays[0].lookups.iter().enumerate() {
            assert_eq!(*tid, 7);
            let [term] = tuple[0].as_slice() else {
                panic!("kept lookup {j} has one term")
            };
            assert!(term.coef.iter().all(|c| *c == Fv::from(2u64)));
            assert_eq!(
                term.src,
                Src::Link {
                    array: 1,
                    cell: 0,
                    map: (0..n).map(|r| Some((j << 1) | r)).collect(),
                },
                "kept lookup {j} reads its own moved cell"
            );
        }
    }

    #[test]
    fn sparse_reader_csr_preserves_cross_family_and_repeated_maps() {
        let n = 1usize << 15;
        let target = Array {
            name: "large sparse reader target",
            family: 0,
            rho: 15,
            r_count: n,
            fixed: false,
            lookups: vec![],
            widths: vec![255],
            rows: vec![],
            values: vec![(0..n).map(|i| Fv::from((i + 1) as u64)).collect()],
        };
        let mut readers = Array {
            name: "many small cross-family readers",
            family: 1,
            rho: 2,
            r_count: 3,
            fixed: false,
            lookups: vec![],
            widths: vec![255],
            rows: vec![],
            values: vec![
                (0..16)
                    .map(|i| {
                        if i / 4 < 3 && i % 4 < 3 {
                            Fv::ONE
                        } else {
                            Fv::ZERO
                        }
                    })
                    .collect(),
            ],
        };
        for i in 0..128 {
            let repeated = (i * 127) % n;
            readers.rows.push([
                vec![Term {
                    src: Src::Link {
                        array: 0,
                        cell: 0,
                        map: vec![Some(repeated), Some(repeated), None, Some(n - 1)],
                    },
                    coef: vec![Fv::from((i + 1) as u64), -Fv::ONE, Fv::ZERO, Fv::from(7)].into(),
                }],
                own(0, 4),
                constant(vec![Fv::from(9); 4]),
            ]);
        }
        let (c, _, _) = UniformCircuit::build(
            "sparse readers",
            vec![target, readers],
            vec![0, 2],
            vec![1, 3],
            vec![],
            12,
            4,
            b"sparse readers",
        );
        // Each placed block's flat plan: per target, its readers' present
        // nonzero reads in reader order, each reader's rows ascending.
        let rd = c.readers();
        for (a, cells) in rd.readers.iter().enumerate() {
            for (cell, list) in cells.iter().enumerate() {
                if c.moved[a][cell].is_some() {
                    continue;
                }
                let plan = c.m_plan(rd, a, cell);
                assert_eq!(plan.offsets.len(), (1usize << c.arrays[a].rho) + 1);
                let mut expected = std::collections::BTreeMap::<usize, Vec<(u32, u32)>>::new();
                for (ri, reader) in list.iter().enumerate() {
                    let (ra, rj, rmat, rt) = reader.at();
                    let term = c.sym_term(ra, rj, rmat, rt).0;
                    let n = 1usize << c.arrays[ra].rho;
                    let base = c.row_base[ra][rj];
                    let mut push = |target: usize, r: usize| {
                        if c.r_present(ra, r) && !bool::from(term.coef.at(r).is_zero()) {
                            expected
                                .entry(target)
                                .or_default()
                                .push((ri as u32, (base + r) as u32));
                        }
                    };
                    match term.src {
                        SrcView::Own(_) => (0..n).for_each(|r| push(r, r)),
                        SrcView::Link { map, .. } => {
                            for r in 0..map.len(n) {
                                if let Some(target) = map.at(r) {
                                    push(target, r);
                                }
                            }
                        }
                        _ => unreachable!(),
                    }
                }
                assert_eq!(
                    plan.entries.len(),
                    expected.values().map(Vec::len).sum::<usize>()
                );
                for r in 0..plan.offsets.len() - 1 {
                    let actual: Vec<(u32, u32)> = plan.entries
                        [plan.offsets[r] as usize..plan.offsets[r + 1] as usize]
                        .iter()
                        .map(|e| {
                            let reader = &plan.readers[e.reader as usize];
                            let slot = e.r as usize;
                            let coef = reader.coef.at(slot);
                            assert_eq!(e.kind == MCoef::Add, coef == Fv::ONE);
                            assert_eq!(e.kind == MCoef::Subtract, coef == -Fv::ONE);
                            (e.reader, u32::try_from(reader.base + slot).unwrap())
                        })
                        .collect();
                    assert_eq!(
                        actual.as_slice(),
                        expected.get(&r).map_or(&[][..], Vec::as_slice),
                        "block {a}:{cell}, target {r}"
                    );
                }
            }
        }
        // Compare the complete gather against direct sparse matrix expansion,
        // including all source-family repetitions and inactive source slots.
        let mut rng = SpikeRng::new(b"sparse reader m-table");
        let rx: Vec<Fv> = (0..c.shape.sx).map(|_| rng.scalar()).collect();
        let ex = eq_table(&rx);
        let weights = [rng.scalar(), rng.scalar(), rng.scalar()];
        let ch = [Fv::from(31), Fv::from(47)];
        let rel = c.instantiate(&c.shape, &ch, None);
        let actual = rel.m_table(&c.shape, &ex, weights[0], weights[1], weights[2]);
        let mut expected = vec![Fv::ZERO; 1usize << c.shape.sz()];
        for (matrix, row, col, value) in c.entries(&ch) {
            expected[col] += weights[matrix] * ex[row] * value;
        }
        assert_eq!(actual, expected);
    }

    fn small() -> (UniformCircuit<Fv>, Instance<Fv>, Witness<Fv>) {
        let (arrays, pi, _) = rp57::<Fv>(2, b"uniform-small");
        let counts = pi.iter().map(|p| 1 << p).collect();
        UniformCircuit::build(
            "uniform-test",
            arrays,
            pi,
            counts,
            Vec::new(),
            11,
            4,
            b"uniform-small",
        )
    }

    #[test]
    fn proof_entropy_refreshes_real_product_masks_and_replays() {
        let (c, inst, wit) = small();
        let mut a = wit.w.clone();
        let mut b = wit.w.clone();
        c.randomize_masks(&mut a, &mut SpikeRng::new(b"private mask proof A"));
        c.randomize_masks(&mut b, &mut SpikeRng::new(b"private mask proof B"));
        assert_ne!(a, b, "fresh entropy changes the actual relation witness");
        let positions: std::collections::HashSet<_> = c
            .product_masks
            .iter()
            .flat_map(|(array, cells, i)| cells.iter().map(|cell| c.cell_index(*array, *cell, *i)))
            .collect();
        for i in 0..a.len() {
            if !positions.contains(&i) {
                assert_eq!(a[i], wit.w[i], "application witness preserved");
            }
        }
        for w in [a, b] {
            let z = crate::r1cs::z_vector(&c.shape, &inst, &Witness { w });
            let (aa, bb, cc) = c.instantiate(&c.shape, &[], None).abc(&c.shape, &z);
            assert!(aa.into_iter().zip(bb).zip(cc).all(|((a, b), c)| a * b == c));
        }
        let gens = crate::ipa::Gens::<Vesta>::new(c.shape.cols());
        let prove = |seed: &[u8]| {
            crate::spartan::prove_circuit(
                &c.shape,
                &gens,
                &inst,
                &wit,
                &mut SpikeRng::new(seed),
                &c,
            )
            .0
        };
        let pa = prove(b"private mask proof A");
        let pb = prove(b"private mask proof B");
        let replay = prove(b"private mask proof A");
        assert_ne!(pa.v, pb.v, "fresh masked scalar disclosures");
        assert_eq!(
            pa.to_bytes(),
            replay.to_bytes(),
            "same-operation preview replay"
        );
        for proof in [pa, pb] {
            assert!(
                crate::spartan::verify_circuit(&c.shape, &gens, &inst, &proof.to_bytes(), &c)
                    .is_ok()
            );
        }
    }

    /// The structured Az/Bz/Cz, M(r_x, .) and A~, B~, C~ equal the expanded
    /// matrices', and the honest witness satisfies the relation.
    #[test]
    fn uniform_relation_matches_its_expansion() {
        let (c, inst, wit) = small();
        let shape = c.shape;
        let rel = c.instantiate(&shape, &[], None);
        let z = crate::r1cs::z_vector(&shape, &inst, &wit);
        let (az, bz, cz) = rel.abc(&shape, &z);
        for x in 0..1 << shape.sx {
            assert_eq!(az[x] * bz[x], cz[x], "row {x} holds");
        }
        let entries = c.entries(&[]);
        let by_array: Vec<_> = (0..c.arrays.len())
            .flat_map(|a| c.entries_of(&[], Some(a)))
            .collect();
        assert_eq!(
            entries, by_array,
            "per-array streaming preserves exact entry order"
        );
        let mut abc = [
            vec![Fv::ZERO; 1 << shape.sx],
            vec![Fv::ZERO; 1 << shape.sx],
            vec![Fv::ZERO; 1 << shape.sx],
        ];
        for &(mat, x, y, v) in &entries {
            abc[mat][x] += v * z[y];
        }
        assert_eq!(
            (az, bz, cz),
            (abc[0].clone(), abc[1].clone(), abc[2].clone())
        );
        let mut rng = SpikeRng::new(b"points");
        let rx: Vec<Fv> = (0..shape.sx).map(|_| rng.scalar()).collect();
        let ry: Vec<Fv> = (0..shape.sz()).map(|_| rng.scalar()).collect();
        let (ex, ey) = (eq_table(&rx), eq_table(&ry));
        let mut evals = [Fv::ZERO; 3];
        for &(mat, x, y, v) in &entries {
            evals[mat] += v * ex[x] * ey[y];
        }
        assert_eq!(
            rel.matrix_evals(&shape, &rx, &ry),
            (evals[0], evals[1], evals[2])
        );
        let (ra, rb, rcc) = (rng.scalar::<Fv>(), rng.scalar::<Fv>(), rng.scalar::<Fv>());
        let mut m = vec![Fv::ZERO; 1 << shape.sz()];
        for &(mat, x, y, v) in &entries {
            m[y] += ex[x] * v * [ra, rb, rcc][mat];
        }
        assert_eq!(rel.m_table(&shape, &ex, ra, rb, rcc), m);
    }

    #[test]
    fn proving_memory_projects_lazy_plans_without_building_them() {
        let (c, _, _) = small();
        assert!(
            c.symbolic.get().is_none() && c.gather.get().is_none() && c.readers.get().is_none()
        );
        let before = c.proving_memory_accounting();
        assert!(
            c.symbolic.get().is_none() && c.gather.get().is_none() && c.readers.get().is_none()
        );
        assert!(before.retained_bytes > 0);
        let _ = c.gather_plan();
        let _ = c.m_plans();
        let after = c.proving_memory_accounting();
        assert!(after.retained_bytes > before.retained_bytes);
        // A proof builds its own gather, readers and block plans whatever the
        // circuit retains; only the symbolic rows are the circuit's.
        assert!(after.additional_peak_bytes < before.additional_peak_bytes);
        assert!(
            after.symbolic_bytes <= before.additional_peak_bytes - after.additional_peak_bytes,
            "the structural projection covers the actual symbolic rows"
        );
        assert_eq!(
            after.accounted_peak_bytes,
            after.retained_bytes + after.additional_peak_bytes
        );
    }

    #[test]
    fn native_word_pool_is_lazy_and_accounted() {
        let (c, _, _) = small();
        let rx = vec![Fv::from(3); c.shape.sx];
        let ry = vec![Fv::from(5); c.shape.sz()];
        let ch = [Fv::from(7), Fv::from(11)];
        let points = [(ch.as_slice(), rx.as_slice(), ry.as_slice())];
        let reference = c.evals_many(&points);
        let before = c.proving_memory_accounting();
        assert!(c.plan().word_scales.get().is_none());
        assert_eq!(c.evals_many_pasta(&points), reference);
        let plan = c.plan();
        let words = plan.word_scales.get().unwrap();
        let bytes = (words.capacity() * size_of::<WordScale>()) as u64;
        assert!(bytes > 0);
        let after = c.proving_memory_accounting();
        assert_eq!(
            after.matrix_program_bytes,
            before.matrix_program_bytes + bytes
        );
        assert_eq!(after.retained_bytes, before.retained_bytes + bytes);
    }

    /// The interval closed forms (one, own, identity, broadcast, shifts by
    /// -1 and +1, constant and geometric coefficients) equal brute-force sums.
    #[test]
    fn closed_forms_match_enumeration() {
        use ff::PrimeField;
        let mut rng = SpikeRng::new(b"closed forms");
        let mut checked = 0;
        for rho in 1..=5usize {
            let n = 1usize << rho;
            let xv: Vec<Fv> = (0..rho).map(|_| rng.scalar()).collect();
            let yv: Vec<Fv> = (0..rho).map(|_| rng.scalar()).collect();
            let e = |bits: &[Fv], r: usize| -> Fv {
                bits.iter()
                    .enumerate()
                    .map(|(t, b)| if (r >> t) & 1 == 1 { *b } else { Fv::ONE - *b })
                    .product()
            };
            let mut intervals: Vec<(usize, usize)> =
                vec![(0, n), (0, n - 1), (1, n), (0, 1), (1, 2)];
            for _ in 0..6 {
                let a = (rng.scalar::<Fv>().to_repr()[0] as usize) % (n + 1);
                let b = (rng.scalar::<Fv>().to_repr()[0] as usize) % (n + 1);
                intervals.push((a.min(b), a.max(b)));
            }
            for (lo, hi) in intervals {
                if hi <= lo {
                    continue;
                }
                for q in [Fv::ONE, rng.scalar()] {
                    let c0: Fv = rng.scalar();
                    let coef: Vec<Fv> = (0..n)
                        .map(|r| {
                            if (lo..hi).contains(&r) {
                                c0 * q.pow_vartime([r as u64])
                            } else {
                                Fv::ZERO
                            }
                        })
                        .collect();
                    // (kind, target per r): one and own need the interval to start at 0
                    // (they map every r below r_count).
                    let k = (rng.scalar::<Fv>().to_repr()[0] as usize) % n;
                    let kinds: Vec<(&str, Vec<Option<usize>>)> = vec![
                        (
                            "identity",
                            (0..n).map(|r| (lo..hi).contains(&r).then_some(r)).collect(),
                        ),
                        (
                            "broadcast",
                            (0..n).map(|r| (lo..hi).contains(&r).then_some(k)).collect(),
                        ),
                        (
                            "down",
                            (0..n)
                                .map(|r| ((lo..hi).contains(&r) && r >= 1).then(|| r - 1))
                                .collect(),
                        ),
                        (
                            "up",
                            (0..n)
                                .map(|r| ((lo..hi).contains(&r) && r + 1 < n).then_some(r + 1))
                                .collect(),
                        ),
                    ];
                    let mut cases: Vec<(String, Option<Vec<Option<usize>>>, bool)> = kinds
                        .into_iter()
                        .map(|(name, map)| (name.to_string(), Some(map), false))
                        .collect();
                    if lo == 0 {
                        cases.push(("one".into(), None, false));
                        cases.push(("own".into(), None, true));
                    }
                    for (name, map, own_target) in cases {
                        let cell = RefCell::new(Builder::<Fv>::new(2 * rho));
                        let tb = &cell;
                        let xs: Vec<V<'_, Fv>> = (0..rho)
                            .map(|i| V {
                                t: tb,
                                s: i as Slot,
                            })
                            .collect();
                        let ys: Vec<V<'_, Fv>> = (0..rho)
                            .map(|i| V {
                                t: tb,
                                s: (rho + i) as Slot,
                            })
                            .collect();
                        let one = V::lift(tb, Fv::ONE);
                        let r_count = if map.is_none() { hi } else { n };
                        let target = match (&map, own_target) {
                            (None, false) => Target::One,
                            (None, true) => Target::Own(&ys),
                            (Some(m), _) => Target::Link(m, &ys),
                        };
                        let Some(v) = r_closed(rho, r_count, &coef, &target, &xs, one) else {
                            // Shifts that leave the interval empty or broken fall back.
                            continue;
                        };
                        let out = v.s;
                        let tape = std::mem::replace(&mut *tb.borrow_mut(), Builder::new(0))
                            .finish([out, out, out]);
                        let got = tape
                            .run(&xv.iter().chain(&yv).copied().collect::<Vec<_>>())
                            .0;
                        let mut want = Fv::ZERO;
                        for r in 0..r_count {
                            let y = match (&map, own_target) {
                                (None, false) => Some(Fv::ONE),
                                (None, true) => Some(e(&yv, r)),
                                (Some(m), _) => m[r].map(|t| e(&yv, t)),
                            };
                            if let Some(y) = y {
                                want += coef[r] * e(&xv, r) * y;
                            }
                        }
                        assert_eq!(
                            got,
                            want,
                            "rho {rho} [{lo}, {hi}) {name} q {}",
                            q == Fv::ONE
                        );
                        checked += 1;
                    }
                }
            }
        }
        assert!(checked > 150, "{checked} closed forms checked");
    }

    /// LogUp: range lookups into a 2^11-entry constant column and pair
    /// lookups into a 16-entry table, from a partial family (6 of 8 ladders).
    fn lookup_circuit() -> (UniformCircuit<Fv>, Instance<Fv>, Witness<Fv>) {
        lookup_test_program::<Fv>()
    }

    pub(crate) fn lookup_test_program<Fv: Scalar>()
    -> (UniformCircuit<Fv>, Instance<Fv>, Witness<Fv>) {
        let (c, i, w, _) = lookup_test_rows();
        (c, i, w)
    }

    fn lookup_test_rows<Fv: Scalar>()
    -> (UniformCircuit<Fv>, Instance<Fv>, Witness<Fv>, Vec<RowFill>) {
        let mut rng = SpikeRng::new(b"logup");
        let slots = 8 * 4;
        let mut x = vec![Fv::ZERO; slots];
        let mut sv = vec![Fv::ZERO; slots];
        let mut s2 = vec![Fv::ZERO; slots];
        for i in 0..slots {
            if (i >> 2) < 6 && (i & 3) < 3 {
                x[i] = rng.below(11);
                let s: Fv = rng.below(4);
                sv[i] = s;
                s2[i] = s * s;
            }
        }
        let arrays = vec![
            Array {
                name: "values",
                family: 0,
                rho: 2,
                r_count: 3,
                fixed: false,
                lookups: vec![(0, vec![own(0, 4)]), (1, vec![own(1, 4), own(2, 4)])],
                widths: vec![11, 4, 8],
                rows: vec![[own(1, 4), own(1, 4), own(2, 4)]],
                values: vec![x, sv, s2],
            },
            Array {
                name: "range table",
                family: 1,
                rho: 11,
                r_count: 2048,
                fixed: true,
                lookups: Vec::new(),
                widths: vec![11],
                rows: Vec::new(),
                values: vec![(0..2048u64).map(Fv::from).collect()],
            },
            Array {
                name: "square table",
                family: 1,
                rho: 4,
                r_count: 16,
                fixed: true,
                lookups: Vec::new(),
                widths: vec![4, 8],
                rows: Vec::new(),
                values: vec![
                    (0..16u64).map(Fv::from).collect(),
                    (0..16u64).map(|a| Fv::from(a * a)).collect(),
                ],
            },
        ];
        UniformCircuit::build_rows(
            "logup-test",
            arrays,
            vec![3, 0],
            vec![6, 1],
            vec![(1, 0), (2, 1)],
            Copies::default(),
            12,
            4,
            b"logup",
            None,
        )
    }

    #[test]
    fn logup_relation_matches_its_expansion_and_refuses() {
        let (c, inst, wit) = lookup_circuit();
        let shape = c.shape;
        let mut rng = SpikeRng::new(b"logup points");
        let ch: Vec<Fv> = vec![rng.scalar(), rng.scalar()];
        let mut w = wit.w.clone();
        let rel = c.instantiate(&shape, &ch, Some(&mut w));
        let z = crate::r1cs::z_vector(&shape, &inst, &Witness { w: w.clone() });
        let (az, bz, cz) = rel.abc(&shape, &z);
        for x in 0..1 << shape.sx {
            assert_eq!(
                az[x] * bz[x],
                cz[x],
                "row {x} holds (lookup rows, table rows, the sum row)"
            );
        }
        let entries = c.entries(&ch);
        let rx: Vec<Fv> = (0..shape.sx).map(|_| rng.scalar()).collect();
        let ry: Vec<Fv> = (0..shape.sz()).map(|_| rng.scalar()).collect();
        let (ex, ey) = (eq_table(&rx), eq_table(&ry));
        let mut evals = [Fv::ZERO; 3];
        let mut m = vec![Fv::ZERO; 1 << shape.sz()];
        let (ra, rb, rcc) = (rng.scalar::<Fv>(), rng.scalar::<Fv>(), rng.scalar::<Fv>());
        for &(mat, x, y, v) in &entries {
            evals[mat] += v * ex[x] * ey[y];
            m[y] += ex[x] * v * [ra, rb, rcc][mat];
        }
        assert_eq!(
            rel.matrix_evals(&shape, &rx, &ry),
            (evals[0], evals[1], evals[2])
        );
        assert_eq!(rel.m_table(&shape, &ex, ra, rb, rcc), m);
        // Proved and verified.
        let gens = crate::ipa::Gens::<Vesta>::new(shape.cols());
        let mut prng = SpikeRng::new(b"logup prove");
        let (proof, _) = crate::spartan::prove_circuit(&shape, &gens, &inst, &wit, &mut prng, &c);
        assert!(
            crate::spartan::verify_circuit(&shape, &gens, &inst, &proof.to_bytes(), &c).is_ok(),
            "honest"
        );
        // A looked-up value outside its table (2048) is refused.
        let mut bad = wit.w.clone();
        bad[c.cell_index(0, 0, 5)] = Fv::from(2048u64);
        let (proof, _) =
            crate::spartan::prove_circuit(&shape, &gens, &inst, &Witness { w: bad }, &mut prng, &c);
        assert!(
            crate::spartan::verify_circuit(&shape, &gens, &inst, &proof.to_bytes(), &c).is_err(),
            "out-of-table refused"
        );
        // A pair that satisfies its row (s * s = s2) but lies outside the 16-entry
        // table (s = 16) is refused by the pair lookup alone.
        let mut bad = wit.w.clone();
        bad[c.cell_index(0, 1, 6)] = Fv::from(16u64);
        bad[c.cell_index(0, 2, 6)] = Fv::from(256u64);
        let (proof, _) =
            crate::spartan::prove_circuit(&shape, &gens, &inst, &Witness { w: bad }, &mut prng, &c);
        assert!(
            crate::spartan::verify_circuit(&shape, &gens, &inst, &proof.to_bytes(), &c).is_err(),
            "a pair outside its table is refused"
        );
    }

    /// Checks every table's multiplicities in `w` against a direct count (the
    /// last equal present entry takes a tuple's lookups); returns the entries
    /// checked.
    fn assert_direct_multiplicities(c: &UniformCircuit<Fv>, w: &[Fv]) -> usize {
        let mut checked = 0;
        for &(va, tid, wa) in &c.tables {
            let slots: Vec<usize> = (0..1usize << c.m(va))
                .filter(|i| c.present(va, *i))
                .collect();
            let entry = |i: usize| -> Vec<Fv> {
                (0..c.arrays[va].cells())
                    .map(|k| w[c.cell_index(va, k, i)])
                    .collect()
            };
            let mut want = vec![0u64; 1usize << c.m(va)];
            for &(a, _, _) in &c.lookup_arrays {
                for i in (0..1usize << c.m(a)).filter(|i| c.present(a, *i)) {
                    for (t, tuple) in &c.arrays[a].lookups {
                        if *t != tid {
                            continue;
                        }
                        let v: Vec<Fv> = tuple.iter().map(|lin| c.eval_w(w, a, lin, i)).collect();
                        let slot = *slots
                            .iter()
                            .rev()
                            .find(|&&s| entry(s) == v)
                            .expect("a looked-up tuple in its table");
                        want[slot] += 1;
                    }
                }
            }
            for &i in &slots {
                assert_eq!(
                    w[c.cell_index(wa, 0, i)],
                    Fv::from(want[i]),
                    "table {tid} entry {i}"
                );
                checked += 1;
            }
        }
        checked
    }

    /// [`lookup_test_program`] with fixed values and its square table a
    /// witness table whose entry 15 repeats entry 3's tuple (3, 9).
    /// Two range-checked cells of one array and a row over both: the build
    /// moves the cells into one chunk array and relinks the row's terms to
    /// its chunks 0 and 1.
    fn chunk_circuit() -> (UniformCircuit<Fv>, Instance<Fv>, Witness<Fv>) {
        chunk_circuit_releasing(|_| {})
    }

    fn chunk_circuit_releasing(
        release: impl Fn(&mut Vec<Vec<Fv>>),
    ) -> (UniformCircuit<Fv>, Instance<Fv>, Witness<Fv>) {
        let mut rng = SpikeRng::new(b"chunks");
        let slots = 8 * 4;
        let (mut x, mut y, mut sum) = (
            vec![Fv::ZERO; slots],
            vec![Fv::ZERO; slots],
            vec![Fv::ZERO; slots],
        );
        for i in 0..slots {
            if (i >> 2) < 6 && (i & 3) < 3 {
                (x[i], y[i]) = (rng.below(11), rng.below(11));
                sum[i] = x[i] + y[i] + y[i];
            }
        }
        let arrays = vec![
            Array {
                name: "ranged values",
                family: 0,
                rho: 2,
                r_count: 3,
                fixed: false,
                lookups: vec![(0, vec![own(0, 4)]), (0, vec![own(1, 4)])],
                widths: vec![11, 11, 12],
                rows: vec![[
                    [own(0, 4), scaled(&own(1, 4), Fv::from(2))].concat(),
                    constant(vec![Fv::ONE; 4]),
                    own(2, 4),
                ]],
                values: vec![x, y, sum],
            },
            Array {
                name: "range table",
                family: 1,
                rho: 11,
                r_count: 2048,
                fixed: true,
                lookups: Vec::new(),
                widths: vec![11],
                rows: Vec::new(),
                values: vec![(0..2048u64).map(Fv::from).collect()],
            },
        ];
        let (c, i, w, _) = UniformCircuit::build_rows_with_release(
            "chunk-test",
            arrays,
            vec![3, 0],
            vec![6, 1],
            vec![(1, 0)],
            Copies::default(),
            12,
            4,
            b"chunks",
            None,
            release,
        );
        assert!(c.arrays.iter().any(|array| array.name == "lookup chunks"));
        (c, i, w)
    }

    fn witness_table_lookup() -> (UniformCircuit<Fv>, Instance<Fv>, Witness<Fv>) {
        let slots = 8 * 4;
        let mut x = vec![Fv::ZERO; slots];
        let mut sv = vec![Fv::ZERO; slots];
        let mut s2 = vec![Fv::ZERO; slots];
        for i in 0..slots {
            if (i >> 2) < 6 && (i & 3) < 3 {
                let s = ((i >> 2) % 4) as u64;
                x[i] = Fv::from((i as u64 * 397) % 2048);
                sv[i] = Fv::from(s);
                s2[i] = Fv::from(s * s);
            }
        }
        let square = |a: u64| if a == 15 { 3 } else { a };
        let arrays = vec![
            Array {
                name: "values",
                family: 0,
                rho: 2,
                r_count: 3,
                fixed: false,
                lookups: vec![(0, vec![own(0, 4)]), (1, vec![own(1, 4), own(2, 4)])],
                widths: vec![11, 4, 8],
                rows: vec![[own(1, 4), own(1, 4), own(2, 4)]],
                values: vec![x, sv, s2],
            },
            Array {
                name: "range table",
                family: 1,
                rho: 11,
                r_count: 2048,
                fixed: true,
                lookups: Vec::new(),
                widths: vec![11],
                rows: Vec::new(),
                values: vec![(0..2048u64).map(Fv::from).collect()],
            },
            Array {
                name: "witness square table",
                family: 1,
                rho: 4,
                r_count: 16,
                fixed: false,
                lookups: Vec::new(),
                widths: vec![4, 8],
                rows: Vec::new(),
                values: vec![
                    (0..16u64).map(|a| Fv::from(square(a))).collect(),
                    (0..16u64)
                        .map(|a| Fv::from(square(a) * square(a)))
                        .collect(),
                ],
            },
        ];
        UniformCircuit::build(
            "logup-witness-table-test",
            arrays,
            vec![3, 0],
            vec![6, 1],
            vec![(1, 0), (2, 1)],
            12,
            4,
            b"logup witness table",
        )
    }

    /// The oblivious count gives the hash index's multiplicities for a fixed
    /// range table, a fixed pair table and a witness table with a repeated
    /// tuple, and the witness-table relation still proves.
    #[test]
    fn table_multiplicities_match_a_direct_count() {
        let (c, _, wit) = lookup_circuit();
        assert_eq!(assert_direct_multiplicities(&c, &wit.w), 2048 + 16);
        let (c, inst, wit) = witness_table_lookup();
        assert!(!c.arrays[c.tables[1].0].fixed, "a witness table");
        assert_eq!(assert_direct_multiplicities(&c, &wit.w), 2048 + 16);
        let square = c.tables[1].2;
        let mult = |i: usize| wit.w[c.cell_index(square, 0, i)];
        // Three instances (p 3) look up (3, 9): the last equal entry takes them.
        assert_eq!((mult(3), mult(15)), (Fv::ZERO, Fv::from(3u64)));
        let gens = crate::ipa::Gens::<Vesta>::new(c.shape.cols());
        let mut rng = SpikeRng::new(b"logup witness table prove");
        let (proof, _) = crate::spartan::prove_circuit(&c.shape, &gens, &inst, &wit, &mut rng, &c);
        assert!(
            crate::spartan::verify_circuit(&c.shape, &gens, &inst, &proof.to_bytes(), &c).is_ok(),
            "honest"
        );
    }

    /// The link phase's recount: a repeated tuple counts on its last entry,
    /// and a tuple in no entry names its reader.
    #[test]
    fn link_table_recount_leaves_equal_entries_to_the_last() {
        // The phased fixture's link-phase nibble table, entry 15 repeating 3.
        let (c, _, wit) = crate::spartan::phase1_tests::phased_fixture::<Fv>(3);
        let &(_, _, wa) = c
            .tables
            .iter()
            .find(|t| c.link_tables.contains(&t.1))
            .expect("a link table");
        let mut w = wit.w.clone();
        c.fill_link(&[3; 32], &mut w);
        let mut want = vec![Fv::ZERO; 16];
        want[15] = Fv::ONE;
        let mult: Vec<Fv> = (0..16).map(|i| w[c.cell_index(wa, 0, i)]).collect();
        assert_eq!(mult, want, "nibble 3 counts on entry 15 alone");
        assert_eq!(assert_direct_multiplicities(&c, &w), 16);
        let mut w = wit.w.clone();
        let failure = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            c.fill_link(&[15; 32], &mut w)
        }))
        .expect_err("nibble 15 is in no entry");
        let message = failure
            .downcast_ref::<String>()
            .cloned()
            .unwrap_or_default();
        assert!(
            message.contains("rho-bound copy and lookup: a link-phase tuple is in table 0"),
            "{message}"
        );
    }

    /// The installed prover runs these row hooks (masks, link phase, second
    /// phase) on the private witness. Each takes a copy of every row holding a
    /// cell it writes, whether or not the value changes, so which rows it owns
    /// follows public positions. The non-uniform circuits' default hooks
    /// (`kern::Rows::write_back`) compare rows by value instead; over a witness
    /// that already holds every value they write, they would take no row.
    #[test]
    fn uniform_row_hooks_take_rows_by_position() {
        let (c, _, wit) = crate::spartan::phase1_tests::phased_fixture::<Fv>(15);
        assert!(c.link_rows(&c.shape) > 0 && c.phase2_challenges() > 0);
        let mut challenges = SpikeRng::new(b"row hook challenges");
        let ch: [Fv; 2] = [challenges.scalar(), challenges.scalar()];
        let run = |w: &[Fv]| -> (usize, Vec<Fv>) {
            let mut rows = crate::kern::Rows::new(w, c.shape.cols());
            c.randomize_masks_rows(&mut rows, &mut SpikeRng::new(b"row hook masks"));
            c.fill_link_rows(&[7; 32], &mut rows);
            drop(c.instantiate_rows(&c.shape, &ch, &mut rows));
            (rows.owned(), rows.to_vec())
        };
        let (owned, filled) = run(&wit.w[..]);
        assert!(owned > 0, "the hooks write rows");
        let (again, refilled) = run(&filled[..]);
        assert_eq!(refilled, filled, "the hooks are deterministic");
        assert_eq!(
            again, owned,
            "rows taken by position, never by comparing values"
        );
    }

    /// The build refuses a copy read unequal to the entry it names, comparing
    /// with the fields' constant-time equality at public positions.
    #[test]
    fn a_copy_read_unequal_to_its_entry_is_refused_at_build() {
        let build = |read: u64| {
            let array = |name, values: Vec<Fv>| Array {
                name,
                family: 0,
                rho: 1,
                r_count: 2,
                fixed: false,
                lookups: Vec::new(),
                widths: vec![255],
                rows: Vec::new(),
                values: vec![values],
            };
            let arrays = vec![
                array("exported", vec![Fv::from(5u64), Fv::from(6u64)]),
                array("importer", vec![Fv::from(read), Fv::from(6u64)]),
            ];
            let copies = Copies {
                exports: vec![Export {
                    array: 0,
                    tuple: vec![own(0, 2)],
                }],
                imports: vec![Import {
                    array: 1,
                    tuple: vec![own(0, 2)],
                    from: vec![Some((0, 0)), Some((0, 1))],
                }],
                ..Default::default()
            };
            UniformCircuit::build_with_copies(
                "copy-refusal-test",
                arrays,
                vec![0],
                vec![1],
                Vec::new(),
                copies,
                10,
                4,
                b"copy refusal",
            )
        };
        let (c, _, _) = build(5);
        assert_eq!(c.copy_counts(), (2, 2), "entries and reads");
        let failure = std::panic::catch_unwind(|| {
            build(7);
        })
        .expect_err("an unequal copy");
        let message = failure
            .downcast_ref::<String>()
            .cloned()
            .unwrap_or_default();
        assert!(
            message.contains("importer slot 0: copied value 0 equals exported slot 0's"),
            "{message}"
        );
    }

    /// Copies across families: `src` (family 0, p < 3) exports (x, y = x^2);
    /// the global `dst` reads five of them as (v, w) (one entry twice, one
    /// never, its sixth read off) and exports w; `back` (family 0) reads w,
    /// except at (p 1, r 0), so its read is off per instance (a mask column).
    fn copy_circuit() -> (UniformCircuit<Fv>, Instance<Fv>, Witness<Fv>) {
        let mut rng = SpikeRng::new(b"copies");
        let src_slot = |p: usize, r: usize| (p << 1) | r;
        let (mut x, mut y) = (vec![Fv::ZERO; 8], vec![Fv::ZERO; 8]);
        for p in 0..3 {
            for r in 0..2 {
                let v: Fv = rng.scalar();
                x[src_slot(p, r)] = v;
                y[src_slot(p, r)] = v * v;
            }
        }
        let reads = [
            Some(src_slot(0, 0)),
            Some(src_slot(0, 1)),
            Some(src_slot(1, 0)),
            Some(src_slot(0, 0)),
            Some(src_slot(2, 1)),
            None,
        ];
        let (mut v, mut w) = (vec![Fv::ZERO; 8], vec![Fv::ZERO; 8]);
        for (r, s) in reads.iter().enumerate() {
            let val = match s {
                Some(s) => x[*s],
                None => rng.scalar(),
            };
            v[r] = val;
            w[r] = val * val;
        }
        let back_src = |p: usize, r: usize| 2 * p + r;
        let mut u = vec![Fv::ZERO; 8];
        for p in 0..3 {
            for r in 0..2 {
                u[src_slot(p, r)] = w[back_src(p, r)];
            }
        }
        let arrays = vec![
            Array {
                name: "src",
                family: 0,
                rho: 1,
                r_count: 2,
                fixed: false,
                lookups: Vec::new(),
                widths: vec![255, 255],
                rows: vec![[own(0, 2), own(0, 2), own(1, 2)]],
                values: vec![x, y],
            },
            Array {
                name: "dst",
                family: 1,
                rho: 3,
                r_count: 6,
                fixed: false,
                lookups: Vec::new(),
                widths: vec![255, 255],
                rows: vec![[own(0, 8), own(0, 8), own(1, 8)]],
                values: vec![v, w],
            },
            Array {
                name: "back",
                family: 0,
                rho: 1,
                r_count: 2,
                fixed: false,
                lookups: Vec::new(),
                widths: vec![255],
                rows: Vec::new(),
                values: vec![u],
            },
        ];
        let mut a_from = vec![None; 8];
        for (r, s) in reads.iter().enumerate() {
            a_from[r] = s.map(|s| (0, s));
        }
        let mut b_from = vec![None; 8];
        for p in 0..3 {
            for r in 0..2 {
                if (p, r) != (1, 0) {
                    b_from[src_slot(p, r)] = Some((1, back_src(p, r)));
                }
            }
        }
        let copies = Copies {
            exports: vec![
                Export {
                    array: 0,
                    tuple: vec![own(0, 2), own(1, 2)],
                },
                Export {
                    array: 1,
                    tuple: vec![own(1, 8)],
                },
            ],
            imports: vec![
                Import {
                    array: 1,
                    tuple: vec![own(0, 8), own(1, 8)],
                    from: a_from,
                },
                Import {
                    array: 2,
                    tuple: vec![own(0, 2)],
                    from: b_from,
                },
            ],
            ..Default::default()
        };
        UniformCircuit::build_with_copies(
            "copy-test",
            arrays,
            vec![2, 0],
            vec![3, 1],
            Vec::new(),
            copies,
            10,
            4,
            b"copies",
        )
    }

    #[test]
    fn copies_match_expansion_prove_and_refuse() {
        let (c, inst, wit) = copy_circuit();
        let shape = c.shape;
        assert_eq!(c.copy_counts(), (6 + 6, 5 + 5), "entries and reads");
        let mut rng = SpikeRng::new(b"copy points");
        let ch: Vec<Fv> = vec![rng.scalar(), rng.scalar()];
        let mut w = wit.w.clone();
        let rel = c.instantiate(&shape, &ch, Some(&mut w));
        let z = crate::r1cs::z_vector(&shape, &inst, &Witness { w: w.clone() });
        let (az, bz, cz) = rel.abc(&shape, &z);
        for x in 0..1 << shape.sx {
            assert_eq!(
                az[x] * bz[x],
                cz[x],
                "row {x} holds (reads, entries, the sum row)"
            );
        }
        let entries = c.entries(&ch);
        let rx: Vec<Fv> = (0..shape.sx).map(|_| rng.scalar()).collect();
        let ry: Vec<Fv> = (0..shape.sz()).map(|_| rng.scalar()).collect();
        let (ex, ey) = (eq_table(&rx), eq_table(&ry));
        let mut evals = [Fv::ZERO; 3];
        let mut m = vec![Fv::ZERO; 1 << shape.sz()];
        let (ra, rb, rcc) = (rng.scalar::<Fv>(), rng.scalar::<Fv>(), rng.scalar::<Fv>());
        for &(mat, x, y, v) in &entries {
            evals[mat] += v * ex[x] * ey[y];
            m[y] += ex[x] * v * [ra, rb, rcc][mat];
        }
        assert_eq!(
            rel.matrix_evals(&shape, &rx, &ry),
            (evals[0], evals[1], evals[2]),
            "compiled evaluation"
        );
        assert_eq!(rel.m_table(&shape, &ex, ra, rb, rcc), m, "M(r_x, .)");
        // The register form over lanes: 11 points (partial groups) give the
        // per-point values for every lane width.
        let pts: Vec<(Vec<Fv>, Vec<Fv>, Vec<Fv>)> = (0..11)
            .map(|_| {
                (
                    (0..2).map(|_| rng.scalar()).collect(),
                    (0..shape.sx).map(|_| rng.scalar()).collect(),
                    (0..shape.sz()).map(|_| rng.scalar()).collect(),
                )
            })
            .collect();
        let one: Vec<(Fv, Fv, Fv)> = pts.iter().map(|(ch, rx, ry)| c.evals(rx, ry, ch)).collect();
        let refs: Vec<(&[Fv], &[Fv], &[Fv])> = pts
            .iter()
            .map(|(ch, rx, ry)| (&ch[..], &rx[..], &ry[..]))
            .collect();
        assert_eq!(c.evals_many(&refs), one, "evals_many");
        let inputs: Vec<Vec<Fv>> = pts
            .iter()
            .map(|(ch, rx, ry)| rx.iter().chain(ry).chain(&ch[..2]).copied().collect())
            .collect();
        let tape = c.plan();
        assert_eq!(
            inputs
                .chunks(4)
                .flat_map(|g| tape.run_lanes::<4>(g))
                .collect::<Vec<_>>(),
            one,
            "4 lanes"
        );
        assert_eq!(
            inputs
                .chunks(8)
                .flat_map(|g| tape.run_lanes::<8>(g))
                .collect::<Vec<_>>(),
            one,
            "8 lanes"
        );
        assert_eq!(
            inputs
                .chunks(16)
                .flat_map(|g| tape.run_lanes::<16>(g))
                .collect::<Vec<_>>(),
            one,
            "16 lanes"
        );
        let gens = crate::ipa::Gens::<Vesta>::new(shape.cols());
        let mut prng = SpikeRng::new(b"copy prove");
        let (proof, _) = crate::spartan::prove_circuit(&shape, &gens, &inst, &wit, &mut prng, &c);
        assert!(
            crate::spartan::verify_circuit(&shape, &gens, &inst, &proof.to_bytes(), &c).is_ok(),
            "honest"
        );
        let verdict = |bad: Vec<Fv>| -> bool {
            let mut prng = SpikeRng::new(b"copy tamper");
            let (proof, _) = crate::spartan::prove_circuit(
                &shape,
                &gens,
                &inst,
                &Witness { w: bad },
                &mut prng,
                &c,
            );
            crate::spartan::verify_circuit(&shape, &gens, &inst, &proof.to_bytes(), &c).is_ok()
        };
        let val = |a: usize, k: usize, i: usize| wit.w[c.cell_index(a, k, i)];
        // A read changed with its own row kept (v + 1, (v + 1)^2).
        let mut bad = wit.w.clone();
        let nv = val(1, 0, 2) + Fv::ONE;
        bad[c.cell_index(1, 0, 2)] = nv;
        bad[c.cell_index(1, 1, 2)] = nv * nv;
        assert!(!verdict(bad), "changed read refused");
        // An entry changed with its own row kept: its reader holds the old value.
        let mut bad = wit.w.clone();
        let nx = val(0, 0, 2) + Fv::ONE;
        bad[c.cell_index(0, 0, 2)] = nx;
        bad[c.cell_index(0, 1, 2)] = nx * nx;
        assert!(!verdict(bad), "changed entry refused");
        // A multiplicity: the entry read twice claimed once.
        let mut bad = wit.w.clone();
        assert_eq!(
            val(c.export_array(0), 0, 0),
            Fv::from(2u64),
            "entry (0, 0) is read twice"
        );
        bad[c.cell_index(c.export_array(0), 0, 0)] = Fv::ONE;
        assert!(!verdict(bad), "changed multiplicity refused");
        // An index column cell (a read pointed at another entry): the key
        // commits the constant rows.
        let mut bad = wit.w.clone();
        let idx = c.index_array(1).expect("dst has index columns");
        bad[c.cell_index(idx, 1, 1)] += Fv::ONE;
        assert!(!verdict(bad), "changed index column refused");
        // Two reads swapped: each value is in the table, at the other address.
        let mut bad = wit.w.clone();
        bad[c.cell_index(2, 0, 0)] = val(2, 0, 1);
        bad[c.cell_index(2, 0, 1)] = val(2, 0, 0);
        assert!(!verdict(bad), "swapped reads refused");
        // dst's sixth read is off: its (v, w) may change, as long as back's
        // read of that w follows.
        let mut bad = wit.w.clone();
        let nv = val(1, 0, 5) + Fv::ONE;
        bad[c.cell_index(1, 0, 5)] = nv;
        bad[c.cell_index(1, 1, 5)] = nv * nv;
        bad[c.cell_index(2, 0, (2 << 1) | 1)] = nv * nv;
        assert!(verdict(bad), "a read that is off does not constrain");
        // back's read at (p 1, r 0) is off by its mask column: its cell may
        // change, but the mask column is constant (in the key).
        let mut bad = wit.w.clone();
        bad[c.cell_index(2, 0, 1 << 1)] += Fv::ONE;
        assert!(verdict(bad), "a read off by its mask does not constrain");
        let bidx = c.index_array(2).expect("back has index columns");
        let mut bad = wit.w.clone();
        assert_eq!(val(bidx, 1, 1 << 1), Fv::ZERO, "mask 0 where off");
        bad[c.cell_index(bidx, 1, 1 << 1)] = Fv::ONE;
        assert!(!verdict(bad), "a changed mask column is refused");
        let mut bad = wit.w.clone();
        bad[c.cell_index(2, 0, (2 << 1) | 1)] += Fv::ONE;
        assert!(!verdict(bad), "a masked-on read still binds");
        // The sparse form wires the copies directly.
        let (g, gshape, ginst, gwit) =
            crate::sparse::General::build(c.to_assembly(), "copy-sparse", 10, 4, b"copy sparse");
        let ggens = crate::ipa::Gens::<Vesta>::new(gshape.cols());
        let (proof, _) =
            crate::spartan::prove_circuit(&gshape, &ggens, &ginst, &gwit, &mut prng, &g);
        assert!(
            crate::spartan::verify_circuit(&gshape, &ggens, &ginst, &proof.to_bytes(), &g).is_ok(),
            "sparse form"
        );
    }

    #[test]
    fn register_representation_preserves_full_width_operands_and_output_aliases() {
        let mask = RegisterInstructions::MASK;
        for (inputs, constant, packed) in [
            (mask + 1, mask, true),
            (mask + 2, mask, false),
            (2, mask + 1, false),
        ] {
            let high = inputs - 1;
            let ops = [
                Op::Scale(high, constant),
                Op::Const(constant),
                Op::Sub(inputs, inputs + 1),
                Op::Mul(inputs + 2, inputs + 2),
                Op::Add(inputs + 3, inputs + 1),
            ];
            let out = [high, inputs + 4, inputs + 4];
            let regs = Regs::of(inputs as usize, &ops, out);
            assert_eq!(matches!(regs.ops, RegisterInstructions::Packed(_)), packed);
            let tape = Tape::<iroha_pasta::Fp> {
                inputs: inputs as usize,
                pool: Vec::new(),
                word_scales: OnceLock::new(),
                out,
                muls: 1,
                scales: 1,
                regs,
            };
            assert!(tape.slot_instructions().eq(ops));
            assert_eq!(tape.regs.out[1], tape.regs.out[2]);
            assert_ne!(tape.regs.out[0], tape.regs.out[1]);
        }
    }

    #[test]
    fn pasta_batch_scales_match_full_products() {
        fn check<F: PastaField>() {
            let pool = [F::from(u64::MAX), -F::from(u64::MAX), F::from_u128(1 << 64)];
            let words = pool.map(WordScale::of);
            assert!(matches!(words[0], WordScale::Positive(u64::MAX)));
            assert!(matches!(words[1], WordScale::Negative(u64::MAX)));
            assert!(matches!(words[2], WordScale::Full));
            let scales = PastaScales {
                pool: &pool,
                words: &words,
            };
            let x = [F::ZERO, F::ONE, -F::ONE, F::from(17)];
            for k in 0..pool.len() {
                assert_eq!(scales.scale(&x, k), pool.as_slice().scale(&x, k));
            }
        }
        check::<iroha_pasta::Fp>();
        check::<iroha_pasta::Fq>();
    }

    #[test]
    fn partial_tape_groups_use_only_occupied_lanes_within_the_worker_budget() {
        #[derive(Default)]
        struct Calls(std::sync::Mutex<Vec<(usize, usize)>>);
        impl<F: Field> ScalePool<F> for Calls {
            fn scale<const L: usize>(&self, x: &[F; L], _: usize) -> [F; L] {
                self.0.lock().unwrap().push((x.as_ptr() as usize, L));
                x.map(|v| v.double())
            }
        }

        fn check<F: PastaField, const L: usize>() {
            // The scale reads register zero. Its address identifies the
            // worker's allocation, and its first width is the allocated width.
            let out = [1; 3];
            let tape = Tape {
                inputs: 1,
                pool: vec![F::from(2)],
                word_scales: OnceLock::new(),
                out,
                muls: 0,
                scales: 1,
                regs: Regs::of(1, &[Op::Scale(0, 0)], out),
            };
            assert_eq!(tape.registers(), 1);
            let points: Vec<_> = (0..3 * L).map(|i| vec![F::from(i as u64)]).collect();
            let expected: Vec<_> = points.iter().map(|p| tape.run(p)).collect();
            for n in 0..=points.len() {
                for budget in [L, 3 * L] {
                    let calls = Calls::default();
                    assert_eq!(
                        tape.run_groups::<L>(&points[..n], budget, &calls),
                        expected[..n]
                    );
                    let calls = calls.0.into_inner().unwrap();
                    assert_eq!(calls.iter().map(|(_, width)| width).sum::<usize>(), n);
                    let mut widths = std::collections::BTreeMap::<usize, usize>::new();
                    for (file, width) in calls {
                        let largest = widths.entry(file).or_default();
                        *largest = (*largest).max(width);
                    }
                    assert!(widths.values().sum::<usize>() <= budget.min(n));
                }
            }
        }

        rayon::ThreadPoolBuilder::new()
            .num_threads(3)
            .build()
            .unwrap()
            .install(|| {
                check::<iroha_pasta::Fp, 4>();
                check::<iroha_pasta::Fp, 8>();
                check::<iroha_pasta::Fp, 16>();
                check::<iroha_pasta::Fq, 4>();
                check::<iroha_pasta::Fq, 8>();
                check::<iroha_pasta::Fq, 16>();
            });
    }

    /// Register reuse must retain inputs and outputs, including aliases,
    /// while releasing dead inputs and last-use operands exactly once.
    #[test]
    fn batched_register_tapes_match_scalar_on_both_fields() {
        fn check<F: PastaField>() {
            let mut rng = SpikeRng::new(b"register lifetime parity");
            for inputs in [0, 1, 7] {
                for seed in 0..24 {
                    let pool: Vec<F> = vec![rng.scalar(), F::from(u64::MAX), -F::from(1 << 42)];
                    let mut ops = vec![Op::Const(0)];
                    for i in 1..64 {
                        let slots = inputs + ops.len();
                        let a = ((seed + 7 * i) % slots) as Slot;
                        let b = if i % 3 == 0 {
                            a
                        } else {
                            ((3 * seed + i) % slots) as Slot
                        };
                        ops.push(match i % 5 {
                            0 => Op::Add(a, b),
                            1 => Op::Sub(a, b),
                            2 => Op::Mul(a, b),
                            3 => Op::Scale(a, (i % pool.len()) as u32),
                            _ => Op::Const((i % pool.len()) as u32),
                        });
                    }
                    let last = (inputs + ops.len() - 1) as Slot;
                    let out = if seed % 2 == 0 {
                        [0, last, last]
                    } else {
                        [last, last - 1, last - 2]
                    };
                    let regs = Regs::of(inputs, &ops, out);
                    let tape = Tape {
                        inputs,
                        pool,
                        word_scales: OnceLock::new(),
                        out,
                        muls: 0,
                        scales: 0,
                        regs,
                    };
                    assert!(tape.slot_instructions().eq(ops.iter().copied()));
                    for count in [0, 1, 3, 4, 5, 8, 9, 16, 17] {
                        let points: Vec<Vec<F>> = (0..count)
                            .map(|_| (0..inputs).map(|_| rng.scalar()).collect())
                            .collect();
                        // Independent slot interpreter, including dead writes, repeated
                        // operands, original inputs as outputs and aliased outputs.
                        let expected: Vec<_> = points
                            .iter()
                            .map(|p| {
                                let mut slots = p.clone();
                                for &op in &ops {
                                    let value = match op {
                                        Op::Add(a, b) => slots[a as usize] + slots[b as usize],
                                        Op::Sub(a, b) => slots[a as usize] - slots[b as usize],
                                        Op::Mul(a, b) => slots[a as usize] * slots[b as usize],
                                        Op::Scale(a, k) => {
                                            slots[a as usize] * tape.pool[k as usize]
                                        }
                                        Op::Const(k) => tape.pool[k as usize],
                                    };
                                    slots.push(value);
                                }
                                let [a, b, c] = out.map(|s| slots[s as usize]);
                                (a, b, c)
                            })
                            .collect();
                        assert!(
                            points
                                .iter()
                                .map(|p| tape.run(p))
                                .eq(expected.iter().copied())
                        );
                        assert_eq!(
                            tape.run_many(&points),
                            expected,
                            "inputs={inputs}, seed={seed}, count={count}"
                        );
                        // Force consecutive groups to reuse a single register
                        // file, including a short final group and empty input.
                        assert_eq!(
                            tape.run_groups::<4>(&points, 4, &tape.pasta_scales()),
                            expected
                        );
                        assert_eq!(
                            points
                                .chunks(4)
                                .flat_map(|p| tape.run_lanes::<4>(p))
                                .collect::<Vec<_>>(),
                            expected
                        );
                        assert_eq!(
                            points
                                .chunks(8)
                                .flat_map(|p| tape.run_lanes::<8>(p))
                                .collect::<Vec<_>>(),
                            expected
                        );
                        assert_eq!(
                            points
                                .chunks(16)
                                .flat_map(|p| tape.run_lanes::<16>(p))
                                .collect::<Vec<_>>(),
                            expected
                        );
                    }
                }
            }
        }
        check::<iroha_pasta::Fp>();
        check::<iroha_pasta::Fq>();
    }

    /// Proved and verified; a changed round cell or a changed link is refused.
    #[test]
    fn uniform_permutations_prove_and_refuse() {
        let (c, inst, wit) = small();
        let shape = c.shape;
        let gens = crate::ipa::Gens::<Vesta>::new(shape.cols());
        let mut rng = SpikeRng::new(b"uniform-prove");
        let (proof, _) = crate::spartan::prove_circuit(&shape, &gens, &inst, &wit, &mut rng, &c);
        assert!(
            crate::spartan::verify_circuit(&shape, &gens, &inst, &proof.to_bytes(), &c).is_ok(),
            "honest"
        );
        for (array, cell, instance) in [(RP_PART7, 5, 9), (RP_PART7, 22, 3), (RP_FULL, 8, 30)] {
            let mut bad = wit.w.clone();
            bad[c.blocks[array][cell].index(instance)] += Fv::ONE;
            let (proof, _) = crate::spartan::prove_circuit(
                &shape,
                &gens,
                &inst,
                &Witness { w: bad },
                &mut rng,
                &c,
            );
            assert!(
                crate::spartan::verify_circuit(&shape, &gens, &inst, &proof.to_bytes(), &c)
                    .is_err(),
                "{} cell {cell} instance {instance} refused",
                c.arrays[array].name
            );
        }
    }

    /// A witness's rows as its content shows them (a fixed row of one 1 in
    /// column 0 counts as a padding row: the prover reads it the same way).
    fn content_rows<F: Scalar>(c: &UniformCircuit<F>, w: &Witness<F>) -> Vec<RowFill> {
        let fixed = c.shape.rows() - c.fixed_rows;
        w.w.chunks(c.shape.cols())
            .enumerate()
            .map(|(r, row)| {
                if row.iter().all(|v| bool::from(v.is_zero())) {
                    RowFill::Zero
                } else if r >= fixed
                    && row[0] == F::ONE
                    && row[1..].iter().all(|v| bool::from(v.is_zero()))
                {
                    RowFill::Unit
                } else {
                    RowFill::Values
                }
            })
            .collect()
    }

    #[test]
    fn helper_batches_cover_full_inversion_chunks_and_the_tail() {
        fn check<F: Scalar>() {
            let count = MAX_HELPER_BATCH * 2 + 19;
            let mut witness = vec![F::ZERO; count];
            let mut batch = Vec::with_capacity(MAX_HELPER_BATCH);
            for i in 0..count {
                let denominator = F::from(i as u64 + 1);
                let expected = F::from((i % 311) as u64);
                batch.push(HelperSlot {
                    index: count - 1 - i,
                    numerator: expected * denominator,
                    denominator,
                    prefix: F::ZERO,
                });
                if batch.len() == MAX_HELPER_BATCH {
                    write_helper_batch(&mut batch, witness.as_mut_slice());
                }
            }
            write_helper_batch(&mut batch, witness.as_mut_slice());
            for (i, value) in witness.iter().rev().enumerate() {
                assert_eq!(*value, F::from((i % 311) as u64));
            }
        }
        check::<iroha_pasta::Fp>();
        check::<iroha_pasta::Fq>();
    }

    /// The build's row account is exact for its witness, and a prover given
    /// it (never reading the zero and padding rows) makes byte for byte the
    /// proof and phase-one digest of the prover that reads every row, on
    /// fixtures with zero rows and padding fixed rows, both curves.
    #[test]
    fn built_row_account_proves_the_same_bytes() {
        use crate::ipa::F;
        use crate::spartan::{
            Link, prepare_linked_phase1, prepare_linked_phase1_built, prove_linked_built,
            prove_linked_circuit,
        };
        use ff::PrimeField;
        fn same<C: iroha_pasta::PastaCurve>(
            name: &str,
            c: &UniformCircuit<F<C>>,
            i: &Instance<F<C>>,
            w: &Witness<F<C>>,
            fill: &[RowFill],
        ) -> [usize; 2] {
            for (r, (built, content)) in fill.iter().zip(content_rows(c, w)).enumerate() {
                assert!(
                    *built == RowFill::Values || *built == content,
                    "{name}: row {r} built {built:?}, holds {content:?}"
                );
            }
            let gens = crate::ipa::Gens::<C>::new(c.shape.cols());
            let seed = format!("E3b rows {name}");
            let rng = || SpikeRng::new(seed.as_bytes());
            let link = Link::First {
                rho: F::<C>::from(7).to_repr(),
                r: F::<C>::from(11).to_repr(),
            };
            let read = prepare_linked_phase1(&c.shape, &gens, i, w, &mut rng(), c);
            let skip = prepare_linked_phase1_built(&c.shape, &gens, i, w, fill, &mut rng(), c);
            assert_eq!(read, skip, "{name}: phase-one digest");
            let (a, da, ra) = prove_linked_circuit(&c.shape, &gens, i, w, &mut rng(), &link, c);
            let (b, db, rb) = prove_linked_built(&c.shape, &gens, i, w, fill, &mut rng(), &link, c);
            assert_eq!(a.to_bytes(), b.to_bytes(), "{name}: proof bytes");
            assert_eq!((da, ra), (db, rb), "{name}: link words");
            [
                fill.iter().filter(|f| **f == RowFill::Zero).count(),
                fill.iter().filter(|f| **f == RowFill::Unit).count(),
            ]
        }
        // One constrained witness, padded to a layout with more fixed rows.
        fn padded<G: Scalar>() -> (UniformCircuit<G>, Instance<G>, Witness<G>, Vec<RowFill>) {
            let build = |target| {
                UniformCircuit::build_rows(
                    "E3b padded rows",
                    vec![Array {
                        name: "one constrained witness",
                        family: 0,
                        rho: 0,
                        r_count: 1,
                        fixed: false,
                        lookups: vec![],
                        widths: vec![255],
                        rows: vec![
                            [own(0, 1), constant(vec![G::ONE]), constant(vec![G::ONE])],
                            [own(0, 1), own(0, 1), constant(vec![G::ONE])],
                        ],
                        values: vec![vec![G::ONE]],
                    }],
                    vec![0],
                    vec![1],
                    vec![],
                    Copies::default(),
                    10,
                    4,
                    b"E3b padded rows",
                    target,
                )
            };
            let natural = build(None).0;
            build(Some(crate::bootstrap_layout::common(&[&natural])))
        }
        fn rp<G: Scalar + iroha_pasta::poseidon::PoseidonField>()
        -> (UniformCircuit<G>, Instance<G>, Witness<G>, Vec<RowFill>) {
            let (arrays, pi, _) = rp57::<G>(2, b"E3 golden rp57");
            let counts = pi.iter().map(|p| 1 << p).collect();
            UniformCircuit::build_rows(
                "E3 golden rp57",
                arrays,
                pi,
                counts,
                Vec::new(),
                Copies::default(),
                11,
                4,
                b"E3 golden rp57 witness",
                None,
            )
        }
        fn check_helpers<C: iroha_pasta::PastaCurve>()
        where
            F<C>: Scalar,
        {
            let (c, i, w, fill) = lookup_test_rows::<F<C>>();
            let start = c.p1_rows + c.pl_rows;
            let mut helpers = start..start + c.p2_rows;
            assert!(!helpers.is_empty());
            assert!(helpers.clone().all(|r| fill[r] == RowFill::Zero));
            let mut rows = crate::kern::Rows::with_fill(&w.w, c.shape.cols(), &fill);
            let mut rng = SpikeRng::new(b"LogUp deferred helper rows");
            c.fill_second_phase(&[rng.scalar(), rng.scalar()], &mut rows);
            assert!(helpers.all(|r| !rows.is_zero_row(r)));
            same::<C>("LogUp deferred helper rows", &c, &i, &w, &fill);
        }
        check_helpers::<Vesta>();
        check_helpers::<iroha_pasta::Ep>();
        let mut never_read = [0usize; 2];
        let mut add = |seen: [usize; 2]| {
            never_read[0] += seen[0];
            never_read[1] += seen[1];
        };
        let (c, i, w, fill) = padded::<Fv>();
        add(same::<Vesta>("padded Vesta", &c, &i, &w, &fill));
        let (c, i, w, fill) = padded::<F<iroha_pasta::Ep>>();
        add(same::<iroha_pasta::Ep>("padded Pallas", &c, &i, &w, &fill));
        let (c, i, w, fill) = rp::<Fv>();
        add(same::<Vesta>("rp57 Vesta", &c, &i, &w, &fill));
        let (c, i, w, fill) = rp::<F<iroha_pasta::Ep>>();
        add(same::<iroha_pasta::Ep>("rp57 Pallas", &c, &i, &w, &fill));
        for (name, (c, i, w)) in [
            (
                "phased",
                crate::spartan::phase1_tests::phased_fixture::<Fv>(15),
            ),
            ("small", small()),
            ("lookup", lookup_circuit()),
            ("copy", copy_circuit()),
        ] {
            let fill = content_rows(&c, &w);
            add(same::<Vesta>(name, &c, &i, &w, &fill));
        }
        println!(
            "E3b rows never read: zero {} padding {}",
            never_read[0], never_read[1]
        );
        assert!(
            never_read[0] > 0 && never_read[1] > 0,
            "the fixtures have zero rows and padding rows"
        );
    }

    #[test]
    fn shared_template_coefficients_preserve_the_matrix_and_proof() {
        for build in [small, lookup_circuit, copy_circuit] {
            let (ordinary, instance, witness) = build();
            let (mut shared, _, _) = build();
            let template_bytes = shared.construction_breakdown()[2];
            shared.share_template_coefficients();
            assert!(
                shared.construction_breakdown()[2] < template_bytes,
                "{}",
                shared.label
            );
            assert_eq!(ordinary.program_digest(), shared.program_digest());
            let generators = crate::ipa::Gens::<Vesta>::new(shared.shape.cols());
            let prove = |c: &UniformCircuit<Fv>| {
                crate::spartan::prove_circuit(
                    &c.shape,
                    &generators,
                    &instance,
                    &witness,
                    &mut SpikeRng::new(b"shared coefficient parity"),
                    c,
                )
                .0
                .to_bytes()
            };
            let proof = prove(&ordinary);
            assert_eq!(prove(&shared), proof);
            assert!(
                crate::spartan::verify_circuit(
                    &shared.shape,
                    &generators,
                    &instance,
                    &proof,
                    &shared,
                )
                .is_ok()
            );
        }
    }

    /// A build that packs its templates midway (as every native operation's
    /// does) gives the builder-form build's circuit: the same witness, row
    /// account, layout, matrix entries, memory plan and compiled program,
    /// and under one entropy the same proof bytes. Fixtures with lookups
    /// into fixed and witness tables, chunked lookups, copies and deferred
    /// LogUp helper rows, the last on both curves.
    #[test]
    fn a_build_that_packs_midway_gives_the_same_circuit_witness_and_proof() {
        use crate::ipa::F;
        fn same<C: iroha_pasta::PastaCurve>(
            build: &dyn Fn() -> (
                UniformCircuit<F<C>>,
                Instance<F<C>>,
                Witness<F<C>>,
                Option<Vec<RowFill>>,
            ),
        ) where
            F<C>: Scalar,
        {
            let (ordinary, instance, witness, fill) = build();
            let (packed, packed_instance, packed_witness, packed_fill) = test_build::packed(build);
            let name = ordinary.label;
            assert!(
                !ordinary.templates_packed() && packed.templates_packed(),
                "{name}"
            );
            assert!(
                packed
                    .arrays
                    .iter()
                    .all(|a| a.rows.is_empty() && a.lookups.is_empty()),
                "{name}: no builder rows remain"
            );
            assert!(witness.w == packed_witness.w, "{name}: the witness");
            assert!(
                instance.io == packed_instance.io,
                "{name}: the public input"
            );
            assert_eq!(fill, packed_fill, "{name}: the row account");
            assert_eq!(ordinary.layout(), packed.layout(), "{name}");
            assert!(
                packed.construction_breakdown()[2] < ordinary.construction_breakdown()[2],
                "{name}: packed templates are smaller"
            );
            // The plan counts read every term's source, map and coefficients.
            assert_eq!(
                packed.phase_memory_accounting(),
                ordinary.phase_memory_accounting(),
                "{name}"
            );
            assert_eq!(packed.sizes(), ordinary.sizes(), "{name}");
            let ch = [F::<C>::from(5), F::<C>::from(11)];
            assert!(packed.entries(&ch) == ordinary.entries(&ch), "{name}");
            assert_eq!(ordinary.program_digest(), packed.program_digest(), "{name}");
            let generators = crate::ipa::Gens::<C>::new(packed.shape.cols());
            let prove = |c: &UniformCircuit<F<C>>| {
                crate::spartan::prove_circuit(
                    &c.shape,
                    &generators,
                    &instance,
                    &witness,
                    &mut SpikeRng::new(b"packed template parity"),
                    c,
                )
                .0
                .to_bytes()
            };
            let proof = prove(&ordinary);
            assert_eq!(prove(&packed), proof, "{name}");
            for verifier in [&ordinary, &packed] {
                assert!(
                    crate::spartan::verify_circuit(
                        &verifier.shape,
                        &generators,
                        &instance,
                        &proof,
                        verifier,
                    )
                    .is_ok(),
                    "{name}"
                );
            }
        }
        for build in [
            small,
            lookup_circuit,
            copy_circuit,
            witness_table_lookup,
            chunk_circuit,
        ] {
            same::<Vesta>(&|| {
                let (c, i, w) = build();
                (c, i, w, None)
            });
        }
        fn rows<C: iroha_pasta::PastaCurve>() -> (
            UniformCircuit<F<C>>,
            Instance<F<C>>,
            Witness<F<C>>,
            Option<Vec<RowFill>>,
        )
        where
            F<C>: Scalar,
        {
            let (c, i, w, fill) = lookup_test_rows::<F<C>>();
            (c, i, w, Some(fill))
        }
        same::<Vesta>(&rows::<Vesta>);
        same::<iroha_pasta::Ep>(&rows::<iroha_pasta::Ep>);
    }

    /// The linked pair of a native operation whose build packed its
    /// templates midway, on a relation with product masks, a link phase,
    /// copies, lookups and a fixed tail, on both curves: the witness, the
    /// retained first phase, the second proof (which fills the link phase
    /// and recounts its tables) and the first proof are byte for byte the
    /// builder form's, and verify against either form.
    #[test]
    fn a_build_that_packs_midway_proves_the_same_linked_pair_on_both_curves() {
        use crate::ipa::F;
        use crate::spartan::{
            Link, prepare_linked_phase1_retained, prove_linked_circuit, verify_linked_circuit,
        };
        fn check<C: iroha_pasta::PastaCurve>()
        where
            F<C>: Scalar,
        {
            let fixture = || crate::spartan::phase1_tests::phased_fixture::<F<C>>(15);
            let (ordinary, instance, witness) = fixture();
            let (packed, packed_instance, packed_witness) = test_build::packed(fixture);
            assert!(!ordinary.templates_packed() && packed.templates_packed());
            assert!(witness.w == packed_witness.w && instance.io == packed_instance.io);
            assert_eq!(ordinary.layout(), packed.layout());
            assert_eq!(ordinary.program_digest(), packed.program_digest());
            let shape = ordinary.shape;
            let generators = crate::ipa::Gens::<C>::new(shape.cols());
            let fill = vec![RowFill::Values; shape.rows()];
            let pair = |c: &UniformCircuit<F<C>>| {
                let retained = prepare_linked_phase1_retained(
                    &shape,
                    &generators,
                    &instance,
                    &witness,
                    &fill,
                    &mut SpikeRng::new(b"packed linked parity, first"),
                    c,
                );
                let d = retained.digest();
                let fallback = |_: &[u8; 32]| panic!("the actual link circuit supplies R");
                let (second, rho, r) = prove_linked_circuit(
                    &shape,
                    &generators,
                    &instance,
                    &witness,
                    &mut SpikeRng::new(b"packed linked parity, second"),
                    &Link::Second { d, rlc: &fallback },
                    c,
                );
                let (first, word, bound) = retained.prove_first(rho, r);
                assert_eq!(
                    (word, bound),
                    (d, r),
                    "{}: the prepared digest and R",
                    c.label
                );
                (first.to_bytes(), second.to_bytes(), d, rho, r)
            };
            let (first, second, d, rho, r) = pair(&ordinary);
            assert_eq!(pair(&packed), (first.clone(), second, d, rho, r));
            for verifier in [&ordinary, &packed] {
                assert_eq!(
                    verify_linked_circuit(
                        &shape,
                        &generators,
                        &instance,
                        &first,
                        &Link::First { rho, r },
                        verifier,
                    )
                    .unwrap(),
                    d
                );
            }
        }
        check::<iroha_pasta::Ep>();
        check::<iroha_pasta::Eq>();
    }

    /// A circuit packed after its build (the same packing, run on a built
    /// circuit) is that circuit too.
    #[test]
    fn packing_a_built_circuit_keeps_its_program_and_entries() {
        for build in [
            small,
            lookup_circuit,
            copy_circuit,
            witness_table_lookup,
            chunk_circuit,
        ] {
            let (ordinary, _, _) = build();
            let (mut packed, _, _) = build();
            packed.pack_templates();
            assert!(packed.templates_packed(), "{}", packed.label);
            let ch = [Fv::from(5), Fv::from(11)];
            assert!(packed.entries(&ch) == ordinary.entries(&ch));
            assert_eq!(ordinary.program_digest(), packed.program_digest());
        }
    }

    /// The compiled program is read from the packed words themselves, and
    /// the chunk relinking is part of them: one changed coefficient vector,
    /// a wrong link (two entries of a map exchanged), a wrong cell, two
    /// chunk links in the wrong order, or a term lost where a row ends on a
    /// chunk link, each gives another program digest, which is what the
    /// engine's exact program check compares (`same_program`).
    #[test]
    fn a_changed_packed_word_or_chunk_link_is_another_program() {
        let mut changed = [0usize; 5];
        for build in [
            small,
            lookup_circuit,
            copy_circuit,
            witness_table_lookup,
            chunk_circuit,
        ] {
            let digest = build().0.program_digest();
            for (word, count) in changed.iter_mut().enumerate() {
                let (mut packed, _, _) = test_build::packed(build);
                assert_eq!(packed.program_digest(), digest, "{}", packed.label);
                if packed.tamper_packed_templates(word) {
                    assert_ne!(
                        packed.program_digest(),
                        digest,
                        "{} word {word}",
                        packed.label
                    );
                    *count += 1;
                }
            }
        }
        assert!(
            changed.iter().all(|count| *count > 0),
            "a coefficient, a link, a cell, a chunk order and a chunk border were each changed: {changed:?}"
        );
    }

    /// A packed build accepts an empty value column only where it made one
    /// itself (a LogUp or table helper): any other is refused.
    #[test]
    #[should_panic(expected = "one value per instance")]
    fn a_packed_build_refuses_an_empty_column_that_is_no_helper() {
        test_build::packed(|| {
            UniformCircuit::<Fv>::build_rows(
                "empty column",
                vec![Array {
                    name: "one constrained witness",
                    family: 0,
                    rho: 0,
                    r_count: 1,
                    fixed: false,
                    lookups: vec![],
                    widths: vec![255],
                    rows: vec![[own(0, 1), constant(vec![Fv::ONE]), constant(vec![Fv::ONE])]],
                    values: vec![Vec::new()],
                }],
                vec![0],
                vec![1],
                vec![],
                Copies::default(),
                10,
                4,
                b"empty column",
                None,
            )
        });
    }

    /// A packed build asks the allocator for its free pages back once its
    /// templates are packed; a build in the builder's form asks nothing.
    #[test]
    fn a_packed_build_returns_free_pages_once() {
        let purges = || crate::prof::counted::purges().1;
        let before = purges();
        let _ = chunk_circuit();
        assert_eq!(purges(), before);
        let _ = test_build::packed(chunk_circuit);
        assert_eq!(purges(), before + 1);
    }

    /// A packed build reads its lookup chunks from the columns they were
    /// made from and holds no copy of them, so it places and releases each
    /// chunk right after the array it reads; a build in the builder's form
    /// copies them and places and releases the copy in the chunk's own turn.
    /// The witness is the same, and both release every private array once.
    #[test]
    fn a_packed_build_holds_no_copy_of_its_lookup_chunks() {
        let build = || {
            let released = std::cell::RefCell::new(Vec::new());
            let (c, _, w) = chunk_circuit_releasing(|values| {
                let slots = values.iter().map(Vec::len).sum::<usize>();
                released.borrow_mut().push(slots);
                release_columns(values);
            });
            assert!(
                c.arrays
                    .iter()
                    .filter(|array| !array.fixed)
                    .all(|array| array.values.is_empty())
            );
            (released.into_inner(), w.w)
        };
        let (copied, witness) = build();
        let (viewed, packed_witness) = test_build::packed(build);
        assert!(witness == packed_witness);
        // The arrays in order: the three ranged columns of 32 slots, the
        // fixed range table (never released), the opening masks the build
        // adds for a circuit without its own (three cells of two slots),
        // then the chunk of both ranged columns: 64 slots and as many of its
        // LogUp helper's in the builder's form, no buffer when packed.
        assert_eq!(copied.len(), viewed.len());
        assert_eq!(copied[..3], [3 * 32, 3 * 2, 2 * 64]);
        assert_eq!(viewed[..3], [3 * 32, 0, 3 * 2]);
    }

    /// Released columns give their whole pages back whatever the allocator
    /// keeps of their blocks (Linux, Android).
    #[test]
    fn released_columns_leave_no_resident_pages() {
        use crate::prof::measured::sample;
        // Blocks of one allocator class, held among others it cannot return.
        let columns = |seed: u64| -> Vec<Vec<Fv>> {
            (0..1024u64)
                .map(|c| (0..2048).map(|i| Fv::from(seed + c * 2048 + i)).collect())
                .collect()
        };
        let (mut private, other) = (columns(1), columns(2));
        let held = sample().anon;
        release_columns(&mut private);
        assert!(private.is_empty());
        let after = sample().anon;
        assert!(other.iter().flatten().all(|v| !bool::from(v.is_zero())));
        // (64 MiB of columns; other tests run beside this one.)
        assert!(
            cfg!(not(any(target_os = "linux", target_os = "android")))
                || held.saturating_sub(after) > 40 << 20,
            "{held} B resident before the release, {after} B after"
        );
    }

    #[test]
    fn shared_instructions_keep_distinct_operands_and_opcodes_across_growth() {
        let mut builder = Builder::<Fv>::new(0x1800_0002);
        // The two public instructions collide even in the full 64-bit hash.
        // Their operands are valid input slots and must keep separate indices.
        let (a, b) = (Op::Add(1, 3), Op::Sub(0x1800_0001, 3));
        assert_eq!(a.compiler_hash(), b.compiler_hash());
        let mut expected = vec![(a, builder.shared(a)), (b, builder.shared(b))];
        assert_ne!(expected[0].1, expected[1].1);
        // A constant occupies an arena slot without entering this table.
        builder.konst(Fv::ZERO);
        for i in 1..1025 {
            for op in [
                Op::Add(i, i + 1),
                Op::Sub(i, i + 1),
                Op::Sub(i + 1, i),
                Op::Mul(i, i + 1),
                Op::Scale(i, i + 1),
            ] {
                let next = (builder.inputs + builder.ops.len()) as Slot;
                assert_eq!(builder.shared(op), next);
                expected.push((op, next));
            }
        }
        for (op, slot) in expected.into_iter().rev() {
            assert_eq!(builder.shared(op), slot);
        }
        assert_eq!(builder.muls, 1024);
        assert_eq!(builder.shared.len(), 5 * 1024 + 2);
    }

    /// A program not compiled yet is digested from its builder without
    /// building the program: the same digest as the compiled program's.
    #[test]
    fn builder_digest_is_the_compiled_programs() {
        for (c, _, _) in [
            small(),
            lookup_circuit(),
            copy_circuit(),
            crate::spartan::phase1_tests::phased_fixture::<Fv>(15),
        ] {
            assert!(c.plan.get().is_none());
            let streamed = c.program_digest();
            assert!(c.plan.get().is_none(), "digesting builds no program");
            let _ = c.plan();
            assert_eq!(streamed, c.program_digest(), "{}", c.label);
        }
    }

    #[test]
    fn zero_private_values_preserve_declared_row_occupancy() {
        let build = |zero_private: bool| {
            let (mut arrays, pi, _) = rp57::<iroha_pasta::Fp>(2, b"public row occupancy");
            if zero_private {
                for array in arrays.iter_mut().filter(|array| !array.fixed) {
                    for values in &mut array.values {
                        values.fill(iroha_pasta::Fp::ZERO);
                    }
                }
            }
            let counts = pi.iter().map(|p| 1 << p).collect();
            let (c, _, w, fill) = UniformCircuit::build_rows(
                "occupancy",
                arrays,
                pi,
                counts,
                vec![],
                Copies::default(),
                11,
                4,
                b"occupied rows",
                None,
            );
            (c.program_digest(), w.w, fill)
        };
        let (program, witness, fill) = build(false);
        let (zero_program, zero_witness, zero_fill) = build(true);
        assert_ne!(witness, zero_witness);
        assert_eq!(program, zero_program);
        assert_eq!(fill, zero_fill);
    }

    #[test]
    fn placing_then_erasing_private_arrays_preserves_witness_and_program() {
        fn check<G: Scalar + iroha_pasta::poseidon::PoseidonField + zeroize::Zeroize>() {
            let build = |erase| {
                let (arrays, pi, _) = rp57::<G>(2, b"private array placement");
                let counts = pi.iter().map(|p| 1 << p).collect();
                UniformCircuit::build_rows_with_release(
                    "placement",
                    arrays,
                    pi,
                    counts,
                    vec![],
                    Copies::default(),
                    11,
                    4,
                    b"placed rows",
                    None,
                    |values| {
                        if erase {
                            zeroize::Zeroize::zeroize(values);
                        }
                    },
                )
            };
            let (original, inputs, witness, rows) = build(false);
            let (erased, new_inputs, new_witness, new_rows) = build(true);
            assert_eq!(witness.w, new_witness.w);
            assert_eq!(inputs.io, new_inputs.io);
            assert_eq!(rows, new_rows);
            assert_eq!(original.program_digest(), erased.program_digest());
            assert!(
                erased
                    .arrays
                    .iter()
                    .filter(|a| !a.fixed)
                    .all(|a| a.values.is_empty())
            );
        }
        check::<iroha_pasta::Fp>();
        check::<iroha_pasta::Fq>();
    }

    /// Proof bytes of the uniform fixtures (lookups, copies, a link phase,
    /// product masks; both curves) and first-phase digests under fixed RNG
    /// streams. The signed v4 profile selects the full-width LogUp transcript.
    /// Prover memory-layout changes must preserve these profile-specific bytes.
    #[test]
    fn prover_bytes_match_the_recorded_proofs() {
        use crate::ipa::F;
        use crate::spartan::{
            Link, prepare_linked_phase1, prove_circuit, prove_linked_circuit, verify_circuit,
            verify_linked_circuit,
        };
        use ff::PrimeField;
        type Built<C> = (UniformCircuit<F<C>>, Instance<F<C>>, Witness<F<C>>);
        fn linked<C: iroha_pasta::PastaCurve>(
            name: &str,
            (c, i, w): Built<C>,
            binding: u64,
            out: &mut Vec<String>,
        ) {
            let gens = crate::ipa::Gens::<C>::new(c.shape.cols());
            let seed = format!("E3 golden {name}");
            let d = prepare_linked_phase1(
                &c.shape,
                &gens,
                &i,
                &w,
                &mut SpikeRng::new(seed.as_bytes()),
                &c,
            );
            let link = Link::First {
                rho: F::<C>::from(7).to_repr(),
                r: F::<C>::from(binding).to_repr(),
            };
            let (proof, d2, r) = prove_linked_circuit(
                &c.shape,
                &gens,
                &i,
                &w,
                &mut SpikeRng::new(seed.as_bytes()),
                &link,
                &c,
            );
            assert_eq!(d, d2);
            let bytes = proof.to_bytes();
            assert_eq!(
                verify_linked_circuit(&c.shape, &gens, &i, &bytes, &link, &c),
                Ok(d)
            );
            out.push(format!("{name} digest {}", blake3::hash(&d).to_hex()));
            out.push(format!(
                "{name} linked {} r {}",
                blake3::hash(&bytes).to_hex(),
                blake3::hash(&r).to_hex()
            ));
        }
        fn rp<C: iroha_pasta::PastaCurve>() -> Built<C>
        where
            F<C>: iroha_pasta::poseidon::PoseidonField,
        {
            let (arrays, pi, _) = rp57::<F<C>>(2, b"E3 golden rp57");
            let counts = pi.iter().map(|p| 1 << p).collect();
            UniformCircuit::build(
                "E3 golden rp57",
                arrays,
                pi,
                counts,
                Vec::new(),
                11,
                4,
                b"E3 golden rp57 witness",
            )
        }
        let mut out = Vec::new();
        linked::<Vesta>("rp57 Vesta", rp::<Vesta>(), 11, &mut out);
        linked::<iroha_pasta::Ep>("rp57 Pallas", rp::<iroha_pasta::Ep>(), 11, &mut out);
        linked::<Vesta>(
            "phased Vesta",
            crate::spartan::phase1_tests::phased_fixture::<Fv>(15),
            14, // the phased relation binds low(rho) + 7
            &mut out,
        );
        linked::<iroha_pasta::Ep>(
            "phased Pallas",
            crate::spartan::phase1_tests::phased_fixture::<F<iroha_pasta::Ep>>(15),
            14, // the phased relation binds low(rho) + 7
            &mut out,
        );
        for (name, (c, i, w)) in [
            ("small", small()),
            ("lookup", lookup_circuit()),
            ("copy", copy_circuit()),
        ] {
            let gens = crate::ipa::Gens::<Vesta>::new(c.shape.cols());
            let seed = format!("E3 golden {name}");
            let (proof, _) = prove_circuit(
                &c.shape,
                &gens,
                &i,
                &w,
                &mut SpikeRng::new(seed.as_bytes()),
                &c,
            );
            let bytes = proof.to_bytes();
            verify_circuit(&c.shape, &gens, &i, &bytes, &c).expect("fixture proof verifies");
            out.push(format!("{name} proof {}", blake3::hash(&bytes).to_hex()));
        }
        for line in &out {
            println!("E3 golden {line}");
        }
        assert_eq!(
            out.iter().map(String::as_str).collect::<Vec<_>>(),
            RECORDED,
            "prover bytes"
        );
    }

    const RECORDED: [&str; 11] = [
        "rp57 Vesta digest f01aff25f43beb8653d3072b68c7ce05df70325bc4348757a4a47601e544c27c",
        "rp57 Vesta linked 0997938c2e3ae7c780a4f7460f763f1ef23de9402cfc8c67ad823022f0c36b87 r 34a95913f6584f315e6e69c3ad141fb48dd4d6f7d95d55527191e8d4cd9cf825",
        "rp57 Pallas digest 3e8f25ad13c67e0707eaf424d2f288d8910ae342c15e5881343678314e007dde",
        "rp57 Pallas linked 966ec7c299336048fd82bf56e45182c573be0fe6b08c606a3b133bc71b01d78e r 34a95913f6584f315e6e69c3ad141fb48dd4d6f7d95d55527191e8d4cd9cf825",
        "phased Vesta digest b134d33af2118fa3533cfb9d644ae3b9bf2f2af9809786b299eb670ddbad672e",
        "phased Vesta linked f9c33a4af74fcafad213979824a3d94f67cd192ad86bb3aad80cb18cf8e0a82e r 865f674c86ac3831f049468d1b7526fc13a94cd2560e6492ed0a3d4f67f830ca",
        "phased Pallas digest 8e501f07b69b81702eb8e97d36803e6a9e3402c61364615924c0432e201cd393",
        "phased Pallas linked eb022bc915bdaedf33083a6dbcfad1e9883688521ec9f340da72b72d2853d2d1 r 865f674c86ac3831f049468d1b7526fc13a94cd2560e6492ed0a3d4f67f830ca",
        "small proof 358a0114118a5f7a24a05f728f5e0dbdc069647b4fb35f0429296c50a8af71be",
        "lookup proof e67019d5d6576e7bf51010c7f6c78096e94f7c4e6d93efb3ea719175c5f298cd",
        "copy proof 4b23deb1bb9c3bc8d4eac70e8e65327685fc1fe5359527ad4aad8f92cb2a995c",
    ];
}
