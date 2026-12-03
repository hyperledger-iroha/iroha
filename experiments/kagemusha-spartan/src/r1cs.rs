//! A uniform toy R1CS whose matrix multilinear extensions the verifier
//! evaluates in O(log n), with Hyrax geometry and a reserved IPA tail.
//!
//! `z = (w || io)`, index bits most significant first: `[sel][row][col]`,
//! `sel = 0` the witness, `sel = 1` the public inputs (`io[0] = 1`). The
//! witness is split into quarters by the top two row bits; the constraint at
//! witness position `(q, rest)` (top `sx - sw` constraint bits zero) is
//!
//! - `q = 0`: `w(0,rest) * w(1,rest) = w(2,rest)` (a 64-bit times 16-bit product)
//! - `q = 1, 2`: `w(q,rest) * 1 = w(q,rest)`
//! - `q = 3`: `w(3,rest)^2 = w(3,rest)` (bits)
//!
//! and the remaining constraints are empty. The last `tail` columns of every
//! row are zero: the opening IPA carries the committed sumcheck round values
//! there. Two `q = 0` gates (row 0, last two active columns) use uniformly
//! random full-width factors: they mask the revealed `v_A, v_B, v_C`.

use ff::Field;
use rayon::prelude::*;

use crate::fs::{Scalar, SpikeRng};
use crate::grid::{eq_eval, pow4};

pub const MASK_COLS: usize = 2;
pub const NUM_PUBLIC: usize = 8;

#[derive(Clone, Copy, Debug)]
pub struct Shape {
    pub label: &'static str,
    /// log2 of the constraint count.
    pub sx: usize,
    pub row_bits: usize,
    pub col_bits: usize,
    /// Variables per committed sumcheck round.
    pub k: usize,
}

impl Shape {
    pub fn sw(&self) -> usize {
        self.row_bits + self.col_bits
    }
    pub fn sz(&self) -> usize {
        self.sw() + 1
    }
    pub fn rows(&self) -> usize {
        1 << self.row_bits
    }
    pub fn cols(&self) -> usize {
        1 << self.col_bits
    }
    fn blocks(&self, vars: usize) -> Vec<usize> {
        let mut blocks = vec![self.k; vars / self.k];
        if vars % self.k != 0 {
            blocks.push(vars % self.k);
        }
        blocks
    }
    pub fn outer_blocks(&self) -> Vec<usize> {
        self.blocks(self.sx)
    }
    pub fn inner_blocks(&self) -> Vec<usize> {
        self.blocks(self.sz())
    }
    /// IPA columns carrying the committed round values: an aligned slot of
    /// 4^k columns per round (grid::slot_positions); a shorter last round
    /// uses its slot's low digits.
    pub fn tail_len(&self) -> usize {
        (self.outer_blocks().len() + self.inner_blocks().len()) * pow4(self.k)
    }
    pub fn active_cols(&self) -> usize {
        self.cols() - self.tail_len()
    }
    /// Exact serialized proof length: rows, outer rounds, `v_A, v_B, v_C`,
    /// inner rounds, IPA `L/R` pairs, folded generator, Schnorr `A, z1, z2`.
    pub fn proof_bytes(&self) -> usize {
        32 * (self.rows()
            + self.outer_blocks().len()
            + 3
            + self.inner_blocks().len()
            + 2 * self.col_bits
            + 4)
    }
    pub fn check(&self) {
        assert!(self.row_bits >= 2, "four quarters of rows");
        assert!(self.k >= 1 && self.k <= 5);
        assert!(self.active_cols() > MASK_COLS, "tail fits the row");
    }
    pub fn quarter(&self, row: usize) -> usize {
        row >> (self.row_bits - 2)
    }
    /// Public width class of a row's bulk values.
    pub fn row_bits_class(&self, row: usize) -> usize {
        [64, 16, 80, 1][self.quarter(row)]
    }
    /// Trailing active columns committed at full width (the masking gates).
    pub fn row_full_tail(&self, row: usize) -> usize {
        if row % (self.rows() / 4) == 0 && self.quarter(row) < 3 {
            MASK_COLS
        } else {
            0
        }
    }
}

#[derive(Clone)]
pub struct Instance<F> {
    pub io: Vec<F>,
}

/// What a witness holds in a Hyrax row as its build wrote it
/// (`UniformCircuit::build_rows`): values to read, nothing at all, or a
/// padding fixed row's single 1 in column 0. Only a caller proving the
/// witness exactly as built may tell the prover; the prover then never reads
/// (nor brings into memory) the zero and padding rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowFill {
    Values,
    Zero,
    Unit,
}

pub struct Witness<F> {
    /// `rows * cols`, row major, zero tail columns.
    pub w: Vec<F>,
}
impl<F: zeroize::Zeroize> zeroize::Zeroize for Witness<F> {
    fn zeroize(&mut self) {
        self.w.iter_mut().for_each(zeroize::Zeroize::zeroize);
    }
}

/// A built witness and its public row layout. Dropping it wipes every
/// written row without materializing the zero and public padding rows.
pub(crate) struct WrittenWitness<S: zeroize::Zeroize> {
    witness: Witness<S>,
    rows: Vec<RowFill>,
}

impl<S: zeroize::Zeroize> WrittenWitness<S> {
    pub(crate) fn new(witness: Witness<S>, rows: Vec<RowFill>) -> Self {
        Self { witness, rows }
    }

    pub(crate) fn rows(&self) -> &[RowFill] {
        &self.rows
    }

    /// Mutable authored values remain under this guard until the proof consumes it.
    pub(crate) fn parts_mut(&mut self) -> (&mut Witness<S>, &[RowFill]) {
        (&mut self.witness, &self.rows)
    }

    pub(crate) fn allocation_bytes(&self) -> usize {
        self.witness.w.capacity() * std::mem::size_of::<S>()
            + self.rows.capacity() * std::mem::size_of::<RowFill>()
    }
}

impl<S: zeroize::Zeroize> std::ops::Deref for WrittenWitness<S> {
    type Target = Witness<S>;

    fn deref(&self) -> &Self::Target {
        &self.witness
    }
}

impl<S: zeroize::Zeroize> Drop for WrittenWitness<S> {
    fn drop(&mut self) {
        let cols = self.witness.w.len() / self.rows.len().max(1);
        for (row, fill) in self.witness.w.chunks_mut(cols.max(1)).zip(&self.rows) {
            if *fill == RowFill::Values {
                row.iter_mut().for_each(zeroize::Zeroize::zeroize);
            }
        }
    }
}

/// A built witness held as layout-indexed rows ([`crate::layout_rows`]): the
/// written rows keep only their placed cells, and every row the prover may
/// later write keeps its public presence. Its public row account is the
/// written witness's. Dropping it wipes every row's values.
pub(crate) struct PackedWitness<S: Scalar + zeroize::Zeroize> {
    cols: usize,
    fill: Vec<RowFill>,
    rows: Vec<Option<crate::layout_rows::PackedRow<S>>>,
    presence: Vec<Option<crate::layout_rows::Presence>>,
}

/// Destination for the native builder once the public witness layout is known.
/// A dense builder has no destination and writes its contiguous witness.
pub(crate) trait IndexedPlacement<S> {
    fn allocate(&mut self, cols: usize, active: usize, presence: &[u64], fill: &[RowFill]);
    fn write(&mut self, index: usize, value: S);
    fn read(&self, index: usize) -> S;
}

impl<S: Scalar + zeroize::Zeroize> IndexedPlacement<S> for Option<PackedWitness<S>> {
    fn allocate(&mut self, cols: usize, active: usize, words: &[u64], fill: &[RowFill]) {
        use crate::layout_rows::{PackedRow, Presence};
        assert_eq!(words.len() * 64, cols * fill.len());
        let mut packed = PackedWitness {
            cols,
            fill: fill.to_vec(),
            rows: Vec::with_capacity(fill.len()),
            presence: Vec::with_capacity(fill.len()),
        };
        for (bits, &kind) in words.chunks_exact(cols / 64).zip(fill) {
            let placed = Presence::from_words(cols, bits).expect("complete row placement");
            assert!(
                placed.end() <= active,
                "placed cells lie in the committed columns"
            );
            if kind == RowFill::Values {
                packed.rows.push(Some(PackedRow::zeros(placed)));
                packed.presence.push(None);
            } else {
                packed.rows.push(None);
                packed
                    .presence
                    .push((kind == RowFill::Zero && !placed.is_empty()).then_some(placed));
            }
        }
        *self = Some(packed);
    }

    fn write(&mut self, index: usize, value: S) {
        let packed = self.as_mut().expect("allocated witness");
        packed.rows[index / packed.cols]
            .as_mut()
            .expect("authored row")
            .set(index % packed.cols, value)
            .expect("authored cell is placed");
    }

    fn read(&self, index: usize) -> S {
        let packed = self.as_ref().expect("allocated witness");
        let (row, col) = (index / packed.cols, index % packed.cols);
        match packed.fill[row] {
            RowFill::Values => packed.rows[row].as_ref().expect("authored row").get(col),
            RowFill::Unit if col == 0 => S::ONE,
            RowFill::Unit | RowFill::Zero => S::ZERO,
        }
    }
}

impl<S: Scalar + zeroize::Zeroize> PackedWitness<S> {
    /// Takes a written witness's placed cells under its public layout
    /// (`presence`: a bit per witness cell, row major). A value at an unplaced
    /// cell, or a placed cell at or beyond `active` committed columns, is
    /// refused; the dense rows are wiped by their own guard either way.
    pub(crate) fn from_written(
        mut written: WrittenWitness<S>,
        presence: &[u64],
        active: usize,
    ) -> Result<Self, crate::layout_rows::LayoutError> {
        Self::take_rows(&mut written, presence, active)
    }

    /// [`Self::from_written`] over the guard: every row packed is wiped in
    /// the guard's buffer and its pages given back before the next is read.
    fn take_rows(
        written: &mut WrittenWitness<S>,
        presence: &[u64],
        active: usize,
    ) -> Result<Self, crate::layout_rows::LayoutError> {
        use crate::layout_rows::{LayoutError, PackedRow, Presence};
        let rows_n = written.rows.len();
        let cols = written.witness.w.len() / rows_n.max(1);
        if rows_n == 0 || cols % 64 != 0 || presence.len() != rows_n * cols / 64 {
            return Err(LayoutError::Shape);
        }
        // Built in place, so an early refusal still wipes the rows already taken.
        let mut out = PackedWitness {
            cols,
            fill: written.rows.clone(),
            rows: Vec::with_capacity(rows_n),
            presence: Vec::with_capacity(rows_n),
        };
        for r in 0..rows_n {
            let fill = written.rows[r];
            let words = &presence[r * (cols / 64)..(r + 1) * (cols / 64)];
            let placed = Presence::from_words(cols, words)?;
            if placed.end() > active {
                return Err(LayoutError::Shape);
            }
            match fill {
                RowFill::Values => {
                    let dense = &written.witness.w[r * cols..(r + 1) * cols];
                    out.rows.push(Some(PackedRow::from_dense(dense, placed)?));
                    out.presence.push(None);
                }
                RowFill::Zero if !placed.is_empty() => {
                    out.rows.push(None);
                    out.presence.push(Some(placed));
                }
                RowFill::Zero | RowFill::Unit => {
                    out.rows.push(None);
                    out.presence.push(None);
                }
            }
            if let Some(Some(row)) = out.rows.last() {
                // The row's placed cells are packed and its absent cells were
                // never written: wipe the placed ones now (the guard's drop
                // then skips the row) and give back every whole page up to
                // here, so that the witness is not resident twice.
                let dense = &mut written.witness.w[..(r + 1) * cols];
                for col in row.presence().columns() {
                    zeroize::Zeroize::zeroize(&mut dense[r * cols + col]);
                }
                written.rows[r] = RowFill::Zero;
                // SAFETY: these cells are wiped or were never written, and
                // nothing reads them again before the buffer is freed.
                unsafe {
                    crate::prof::discard_pages(
                        dense.as_mut_ptr().cast(),
                        std::mem::size_of_val(dense),
                    );
                }
            }
        }
        Ok(out)
    }

    pub(crate) fn fill(&self) -> &[RowFill] {
        &self.fill
    }

    /// Cells of the witness half (`rows * cols`).
    pub(crate) fn cells(&self) -> usize {
        self.fill.len() * self.cols
    }

    /// The prover's row view parts: columns, the row account, the written
    /// rows and the presence of the unwritten rows the prover may write.
    #[allow(clippy::type_complexity)]
    pub(crate) fn parts_mut(
        &mut self,
    ) -> (
        usize,
        &[RowFill],
        &mut [Option<crate::layout_rows::PackedRow<S>>],
        &[Option<crate::layout_rows::Presence>],
    ) {
        (self.cols, &self.fill, &mut self.rows, &self.presence)
    }

    pub(crate) fn allocation_bytes(&self) -> usize {
        self.rows
            .iter()
            .flatten()
            .map(crate::layout_rows::PackedRow::heap_bytes)
            .sum::<usize>()
            + self
                .presence
                .iter()
                .flatten()
                .map(|p| p.heap_bytes())
                .sum::<usize>()
            + self.fill.capacity() * std::mem::size_of::<RowFill>()
            + self.rows.capacity() * std::mem::size_of::<Option<crate::layout_rows::PackedRow<S>>>()
            + self.presence.capacity() * std::mem::size_of::<Option<crate::layout_rows::Presence>>()
    }
}

impl<S: Scalar + zeroize::Zeroize> Drop for PackedWitness<S> {
    fn drop(&mut self) {
        for row in self.rows.iter_mut().flatten() {
            row.values_mut()
                .iter_mut()
                .for_each(zeroize::Zeroize::zeroize);
        }
    }
}

#[cfg(test)]
mod written_witness_tests {
    use super::{PackedWitness, RowFill, Witness, WrittenWitness};
    use ff::Field;
    use iroha_pasta::Fp;
    use std::cell::Cell;

    /// Packing takes every placed cell, wipes each row it took from the dense
    /// buffer and leaves the guard nothing to wipe again; a refusal leaves the
    /// rows it had not taken under the guard.
    #[test]
    fn packing_wipes_the_dense_rows_it_takes() {
        // Four rows of 8,192 columns (256 KiB each): values in every third
        // column, an unwritten placed row, a padding row, values again.
        let cols = 1 << 13;
        let placed = |r: usize, c: usize| match r {
            0 | 1 | 3 => c % 3 == r % 3,
            _ => c == 0,
        };
        let mut presence = vec![0u64; 4 * cols / 64];
        let mut w = vec![Fp::ZERO; 4 * cols];
        for r in 0..4 {
            for c in (0..cols).filter(|c| placed(r, *c)) {
                presence[(r * cols + c) / 64] |= 1 << (c % 64);
                if r != 1 {
                    w[r * cols + c] = Fp::from((r * cols + c + 1) as u64);
                }
            }
        }
        let fill = vec![
            RowFill::Values,
            RowFill::Zero,
            RowFill::Unit,
            RowFill::Values,
        ];
        let original = w.clone();
        let guard = |w: &[Fp]| WrittenWitness::new(Witness { w: w.to_vec() }, fill.clone());
        let mut written = guard(&w);
        let packed = PackedWitness::take_rows(&mut written, &presence, cols).expect("placed rows");
        assert_eq!(packed.fill(), fill);
        for r in [0, 3] {
            let row = packed.rows[r].as_ref().expect("a written row");
            assert!((0..cols).all(|c| row.get(c) == original[r * cols + c]));
            assert!(
                written.w[r * cols..(r + 1) * cols]
                    .iter()
                    .all(|x| bool::from(x.is_zero()))
            );
        }
        assert!(packed.rows[1].is_none() && packed.presence[1].is_some());
        assert!(written.rows().iter().all(|f| *f != RowFill::Values));
        // A value at an unplaced cell of the last row: the first row was
        // taken, the last stays the guard's to wipe.
        w[3 * cols + 1] = Fp::ONE;
        let mut written = guard(&w);
        assert!(PackedWitness::take_rows(&mut written, &presence, cols).is_err());
        assert_eq!(written.rows()[0], RowFill::Zero);
        assert_eq!(written.rows()[3], RowFill::Values);
        assert!(written.w[3 * cols + 1] == Fp::ONE);
    }

    struct ObserveWipe<'a>(&'a Cell<usize>);

    impl zeroize::Zeroize for ObserveWipe<'_> {
        fn zeroize(&mut self) {
            self.0.set(self.0.get() + 1);
        }
    }

    #[test]
    fn releasing_or_unwinding_a_built_witness_wipes_only_written_rows() {
        for unwind in [false, true] {
            let cells = [const { Cell::new(0) }; 6];
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let _witness = WrittenWitness::new(
                    Witness {
                        w: cells.iter().map(ObserveWipe).collect(),
                    },
                    vec![RowFill::Values, RowFill::Zero, RowFill::Unit],
                );
                if unwind {
                    panic!("exercise the guard when proving unwinds");
                }
            }));
            assert_eq!(outcome.is_err(), unwind);
            assert_eq!(cells.map(Cell::into_inner), [1, 1, 0, 0, 0, 0]);
        }
    }
}

/// The relation a proof is about (the toy uniform R1CS, or a sparse circuit).
/// `z = (w || io)` padded to `2^sz`.
pub trait Rel<F: Scalar>: Sync {
    fn abc(&self, shape: &Shape, z: &[F]) -> (Vec<F>, Vec<F>, Vec<F>);
    /// One past the last row that can contain a matrix entry, by public layout.
    fn constraint_extent(&self, shape: &Shape) -> usize {
        1 << shape.sx
    }
    /// The outer rounds are done: what only they read may go.
    fn outer_done(&mut self) {}
    fn m_table(&self, shape: &Shape, ex: &[F], ra: F, rb: F, rc: F) -> Vec<F>;
    /// `M(r_x, .)` as the prover holds it: the witness half dense, the public
    /// half only up to its last nonzero entry.
    fn m_table_split(&self, shape: &Shape, ex: &[F], ra: F, rb: F, rc: F) -> crate::kern::Split<F> {
        crate::kern::Split::from_full(self.m_table(shape, ex, ra, rb, rc))
    }
    /// [`Rel::m_table_split`] at `ex = eq(r_x, .)`, given `r_x` (a relation
    /// may never hold the whole equality table).
    fn m_table_split_at(
        &self,
        shape: &Shape,
        rx: &[F],
        ra: F,
        rb: F,
        rc: F,
    ) -> crate::kern::Split<F> {
        let ex = crate::prof::time("i.eq", || crate::grid::eq_table(rx));
        self.m_table_split(shape, &ex, ra, rb, rc)
    }
    /// The first inner round over `M(r_x, .)` and `z`, the relation's last
    /// use: hand the opening values to `challenge` and fold M by the
    /// challenges it draws after committing them. By default from the whole
    /// split table ([`Rel::m_table_split_at`]), the relation dropped first.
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
        let m = crate::prof::time("i.mtable", || {
            self.m_table_split_at(shape, rx, rabc[0], rabc[1], rabc[2])
        });
        drop(self);
        crate::kern::first_inner_split(basis, m, z, challenge)
    }
    fn matrix_evals(&self, shape: &Shape, rx: &[F], ry: &[F]) -> (F, F, F);
    /// Nonzero entries of A, B and C (0 when the relation is structured).
    fn nnz(&self) -> [usize; 3] {
        [0; 3]
    }
    /// [`Rel::abc`] of `z = (w || io)` as the prover holds it: the witness in
    /// its rows, the public half its tail (copied whole by default).
    /// `Az, Bz, Cz` at the rows of `ranges` for the selected matrices,
    /// written to `out[m]` range after range (each output starts zeroed).
    /// `false` when the relation cannot, and the prover holds the whole
    /// tables instead.
    fn abc_ranges(
        &self,
        _shape: &Shape,
        _z: &crate::kern::ZView<'_, '_, F>,
        _ranges: &[std::ops::Range<usize>],
        _mats: [bool; 3],
        _out: &mut [Vec<F>; 3],
    ) -> bool {
        false
    }
    fn abc_rows(
        &self,
        shape: &Shape,
        z: &crate::kern::ZView<'_, '_, F>,
    ) -> (Vec<F>, Vec<F>, Vec<F>) {
        let mut full = crate::kern::zeroed(2 << shape.sw());
        let half = 1usize << shape.sw();
        full[..half].copy_from_slice(&z.rows.to_vec());
        full[half..half + z.tail.len()].copy_from_slice(z.tail);
        self.abc(shape, &full)
    }
}

pub struct Toy;

impl<F: Scalar> Rel<F> for Toy {
    fn abc(&self, shape: &Shape, z: &[F]) -> (Vec<F>, Vec<F>, Vec<F>) {
        abc(shape, &z[..1 << shape.sw()])
    }
    fn m_table(&self, shape: &Shape, ex: &[F], ra: F, rb: F, rc: F) -> Vec<F> {
        m_table(shape, ex, ra, rb, rc)
    }
    fn matrix_evals(&self, shape: &Shape, rx: &[F], ry: &[F]) -> (F, F, F) {
        matrix_evals(shape, rx, ry)
    }
}

/// A circuit: its relation, possibly with a second witness phase whose rows
/// and constraints depend on challenges drawn after the first phase's rows
/// are committed (the LogUp argument).
pub trait Circuit<F: Scalar>: Sync {
    /// Refresh only explicitly designated independent product gates before any
    /// commitment. Replaying the same proof RNG reproduces the same first phase.
    fn randomize_masks(&self, _w: &mut [F], _rng: &mut SpikeRng) {}

    fn phase1_rows(&self, shape: &Shape) -> usize {
        shape.rows()
    }
    fn phase2_challenges(&self) -> usize {
        0
    }
    /// The relation once the phase-2 challenges are known; the prover also
    /// fills the phase-2 rows of `w`.
    fn instantiate<'a>(
        &'a self,
        shape: &Shape,
        ch: &[F],
        w: Option<&mut [F]>,
    ) -> Box<dyn Rel<F> + 'a>;
    /// Per-row bit bounds for lane commits; None keeps the toy's row classes.
    fn row_bounds(&self, _shape: &Shape) -> Option<Vec<usize>> {
        None
    }
    /// The public placement of the witness half: a bit per cell, row major,
    /// set where the build places a present cell (every cell the build or the
    /// prover writes). None keeps the prover's dense rows.
    fn row_presence(&self) -> Option<&[u64]> {
        None
    }
    /// Trailing Hyrax rows that hold public constant columns. Their
    /// commitments belong to the verification key (unblinded, computed once
    /// by `spartan::fixed_commitments`), so proofs omit them and the verifier
    /// substitutes the key's.
    fn fixed_rows(&self, _shape: &Shape) -> usize {
        0
    }
    /// The fixed rows' values, row major (`fixed_rows * cols`), without the
    /// wallet rows (`wallet_rows`), whose values are the prover's.
    fn fixed_values(&self, _shape: &Shape) -> Vec<F> {
        Vec::new()
    }
    /// Row `k` of [`Circuit::fixed_values`] (`cols` values), without the rest.
    fn fixed_row(&self, shape: &Shape, k: usize) -> Vec<F> {
        let cols = shape.cols();
        self.fixed_values(shape)[k * cols..(k + 1) * cols].to_vec()
    }
    /// The committed public columns of fixed row `k`. A missing suffix
    /// represents zero scalars. Other circuits retain their full row check.
    fn fixed_commitment_prefix(&self, shape: &Shape, k: usize) -> Vec<F> {
        let mut row = self.fixed_row(shape, k);
        assert_eq!(row.len(), shape.cols(), "fixed rows are whole rows");
        row.truncate(shape.active_cols());
        row
    }
    /// The first of the fixed rows, holding one wallet's own constants (its
    /// key's comb tables): committed with blind 0 like the others and left out
    /// of proofs, but their commitments come from the instance (`wallet_io`)
    /// rather than the key, so one circuit serves every wallet. Counted in
    /// `fixed_rows`, before the key's rows.
    fn wallet_rows(&self) -> usize {
        0
    }
    /// The io index of the wallet rows' commitments: four 128-bit limbs per
    /// row (x low, x high, y low, y high).
    fn wallet_io(&self) -> Option<usize> {
        None
    }
    /// Public inputs fixed after the second-phase challenges (late io): their
    /// io indices, in the order the proof carries them. The transcript
    /// absorbs their digest right after those challenges.
    fn late_slots(&self) -> Vec<usize> {
        Vec::new()
    }
    /// The late io values in a witness filled for the second phase.
    fn late_values(&self, _w: &[F]) -> Vec<F> {
        Vec::new()
    }
    /// Hyrax rows committed after the pair link's word and before the
    /// second-phase challenges (the link phase): values that follow the
    /// link's rho, such as the cross-circuit binding chain. 0 without one.
    fn link_rows(&self, _shape: &Shape) -> usize {
        0
    }
    /// The link's io: the io slots the link's rho and R fill, as this
    /// circuit reads them. Prover and verifier both set them from the
    /// transcript (rho) and the link (R), so proofs do not carry them; they
    /// lie past the header's io. The circuit pins its binding value to R
    /// there, so a proof whose chain does not end at R fails.
    fn link_io(&self, _rho: &[u8; 32], _r: &[u8; 32]) -> Vec<(usize, F)> {
        Vec::new()
    }
    /// Fills the link phase's cells of `w` once rho is known.
    fn fill_link(&self, _rho: &[u8; 32], _w: &mut [F]) {}
    /// The binding value R the circuit computed (from its filled witness):
    /// the second proof's prover takes the link's R from it. None without
    /// one.
    fn binding_r(&self, _w: &[F]) -> Option<[u8; 32]> {
        None
    }
    /// The prover's accounted memory (retained and phase peaks) for
    /// measurement lines; empty when the circuit does not account it.
    fn memory_note(&self) -> String {
        String::new()
    }

    // The prover's witness hooks on its copy-on-write rows. By default each
    // copies the whole witness and calls the slice hook.

    /// [`Circuit::randomize_masks`] on the prover's rows.
    fn randomize_masks_rows(&self, w: &mut crate::kern::Rows<'_, F>, rng: &mut SpikeRng) {
        let mut full = w.to_vec();
        self.randomize_masks(&mut full, rng);
        w.write_back(&full);
    }
    /// [`Circuit::fill_link`] on the prover's rows.
    fn fill_link_rows(&self, rho: &[u8; 32], w: &mut crate::kern::Rows<'_, F>) {
        let mut full = w.to_vec();
        self.fill_link(rho, &mut full);
        w.write_back(&full);
    }
    /// [`Circuit::instantiate`] filling the prover's rows.
    fn instantiate_rows<'a>(
        &'a self,
        shape: &Shape,
        ch: &[F],
        w: &mut crate::kern::Rows<'_, F>,
    ) -> Box<dyn Rel<F> + 'a> {
        let mut full = w.to_vec();
        let rel = self.instantiate(shape, ch, Some(&mut full));
        w.write_back(&full);
        rel
    }
    /// [`Circuit::late_values`] of the prover's rows.
    fn late_values_rows(&self, w: &crate::kern::Rows<'_, F>) -> Vec<F> {
        self.late_values(&w.to_vec())
    }
    /// [`Circuit::binding_r`] of the prover's rows.
    fn binding_r_rows(&self, w: &crate::kern::Rows<'_, F>) -> Option<[u8; 32]> {
        self.binding_r(&w.to_vec())
    }
}

/// `io` with the link's io slots set.
pub fn io_with_link<S: Scalar>(io: &[S], link: &[(usize, S)]) -> Vec<S> {
    let mut out = io.to_vec();
    for &(s, v) in link {
        if out.len() <= s {
            out.resize(s + 1, S::ZERO);
        }
        out[s] = v;
    }
    out
}

pub struct ToyCircuit;

impl<F: Scalar> Circuit<F> for ToyCircuit {
    fn instantiate<'a>(
        &'a self,
        _shape: &Shape,
        _ch: &[F],
        _w: Option<&mut [F]>,
    ) -> Box<dyn Rel<F> + 'a> {
        Box::new(Toy)
    }
}

pub fn sample<F: Scalar>(shape: &Shape, rng: &mut SpikeRng) -> (Instance<F>, Witness<F>) {
    let (rows, cols, active) = (shape.rows(), shape.cols(), shape.active_cols());
    let quarter_rows = rows / 4;
    let mut w = vec![F::ZERO; rows * cols];
    for r in 0..quarter_rows {
        for c in 0..active {
            let mask = r == 0 && c >= active - MASK_COLS;
            let a: F = if mask { rng.scalar() } else { rng.below(64) };
            let b: F = if mask { rng.scalar() } else { rng.below(16) };
            w[r * cols + c] = a;
            w[(quarter_rows + r) * cols + c] = b;
            w[(2 * quarter_rows + r) * cols + c] = a * b;
        }
    }
    for r in 3 * quarter_rows..rows {
        for c in 0..active {
            w[r * cols + c] = rng.below(1);
        }
    }
    let mut io = vec![F::ONE];
    for _ in 1..NUM_PUBLIC {
        io.push(rng.below(64));
    }
    (Instance { io }, Witness { w })
}

/// `z = (w || io)` padded to `2^sz`.
pub fn z_vector<F: Scalar>(shape: &Shape, inst: &Instance<F>, wit: &Witness<F>) -> Vec<F> {
    let half = 1 << shape.sw();
    // The public half is zero beyond the io: its pages are never written.
    let mut z = crate::kern::zeroed(2 * half);
    z[..half].copy_from_slice(&wit.w);
    z[half..half + inst.io.len()].copy_from_slice(&inst.io);
    z
}

/// `(Az, Bz, Cz)` over all `2^sx` constraints.
pub fn abc<F: Scalar>(shape: &Shape, w: &[F]) -> (Vec<F>, Vec<F>, Vec<F>) {
    let m = 1 << shape.sx;
    let nw = 1 << shape.sw();
    let qsz = nw / 4;
    let mut a = vec![F::ZERO; m];
    let mut b = vec![F::ZERO; m];
    let mut c = vec![F::ZERO; m];
    a[..nw]
        .par_iter_mut()
        .zip(b[..nw].par_iter_mut())
        .zip(c[..nw].par_iter_mut())
        .enumerate()
        .for_each(|(x, ((a, b), c))| {
            let (q, rest) = (x / qsz, x % qsz);
            match q {
                0 => {
                    *a = w[rest];
                    *b = w[qsz + rest];
                    *c = w[2 * qsz + rest];
                }
                1 | 2 => {
                    *a = w[x];
                    *b = F::ONE;
                    *c = w[x];
                }
                _ => {
                    *a = w[x];
                    *b = w[x];
                    *c = w[x];
                }
            }
        });
    (a, b, c)
}

/// `M(y) = sum_x eq(r_x, x) (rA A + rB B + rC C)(x, y)` for every `y`.
pub fn m_table<F: Scalar>(shape: &Shape, ex: &[F], ra: F, rb: F, rc: F) -> Vec<F> {
    let nw = 1 << shape.sw();
    let qsz = nw / 4;
    let mut m = vec![F::ZERO; 2 * nw];
    let rac = ra + rc;
    let rabc = ra + rb + rc;
    m[..nw].par_iter_mut().enumerate().for_each(|(y, value)| {
        let (q, rest) = (y / qsz, y % qsz);
        *value = match q {
            0 => ra * ex[rest],
            1 => rb * ex[rest] + rac * ex[qsz + rest],
            2 => rc * ex[rest] + rac * ex[2 * qsz + rest],
            _ => rabc * ex[3 * qsz + rest],
        };
    });
    let ones: F = ex[qsz..3 * qsz]
        .par_iter()
        .copied()
        .reduce(|| F::ZERO, |x, y| x + y);
    m[nw] = rb * ones;
    m
}

fn bit<F: Field>(r: F, b: usize) -> F {
    if b == 1 { r } else { F::ONE - r }
}

fn eq_quarter<F: Field>(r: &[F], q: usize) -> F {
    bit(r[0], (q >> 1) & 1) * bit(r[1], q & 1)
}

/// `(A~(rx, ry), B~(rx, ry), C~(rx, ry))` in O(log n).
pub fn matrix_evals<F: Scalar>(shape: &Shape, rx: &[F], ry: &[F]) -> (F, F, F) {
    let (rx_hi, rx_w) = rx.split_at(shape.sx - shape.sw());
    let (rx_q, rx_rest) = rx_w.split_at(2);
    let r_sel = ry[0];
    let ry_w = &ry[1..];
    let (ry_q, ry_rest) = ry_w.split_at(2);
    let z_hi: F = rx_hi.iter().map(|r| F::ONE - r).product();
    let e = eq_eval(rx_rest, ry_rest);
    let ws = F::ONE - r_sel;
    let io0: F = ry_w.iter().map(|r| F::ONE - r).product();
    let diag: F = (1..4)
        .map(|q| eq_quarter(rx_q, q) * eq_quarter(ry_q, q))
        .sum();
    let a = z_hi * ws * e * (eq_quarter(rx_q, 0) * eq_quarter(ry_q, 0) + diag);
    let b = z_hi
        * (ws
            * e
            * (eq_quarter(rx_q, 0) * eq_quarter(ry_q, 1)
                + eq_quarter(rx_q, 3) * eq_quarter(ry_q, 3))
            + r_sel * io0 * (eq_quarter(rx_q, 1) + eq_quarter(rx_q, 2)));
    let c = z_hi * ws * e * (eq_quarter(rx_q, 0) * eq_quarter(ry_q, 2) + diag);
    (a, b, c)
}

/// `io~(r)` over the `sw` witness-index variables.
pub fn io_eval<F: Scalar>(shape: &Shape, io: &[F], r: &[F]) -> F {
    let sw = shape.sw();
    io.iter()
        .enumerate()
        .map(|(i, value)| {
            let weight: F = (0..sw)
                .map(|j| bit(r[j], (i >> (sw - 1 - j)) & 1))
                .product();
            *value * weight
        })
        .sum()
}
