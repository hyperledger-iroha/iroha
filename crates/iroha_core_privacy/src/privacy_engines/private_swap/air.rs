//! Statement-derived SHA rows, copy permutation and LadderV1 arithmetic schedule.

use super::relation::*;
pub(super) use crate::privacy_engines::transparent_stark::GoldilocksFieldV1 as F;
use crate::privacy_engines::{
    ivm_private_note::{
        HASH_FRAME_DOMAIN_V1, NOTE_COMMITMENT_DOMAIN_V1, PrivateNotePlaintextV1, air::*,
    },
    proof_managed_note_stark::{
        NoteCopyCellPolicyV1, NoteCopyScheduleV1, ProofManagedNoteStarkErrorV1,
    },
};
use iroha_private_swap_math::Direction;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

pub(super) const ACC: usize = PRIVATE_NOTE_BASE_WIDTH_V1;
pub(super) const BASE: usize = ACC + 1;
pub(super) const SIZE: usize = PRIVATE_NOTE_TRACE_SIZE_V1;
pub(super) const EXTRA_FIXED: usize = 11;
type HashRole = ();
#[derive(Debug)]
pub(super) enum AirError {
    Assignment,
    Resource,
    Sha256,
    Topology,
}

impl From<AirError> for ProofManagedNoteStarkErrorV1 {
    fn from(e: AirError) -> Self {
        match e {
            AirError::Resource => Self::Resource,
            _ => Self::InvalidTrace,
        }
    }
}

#[derive(Default, Clone, Copy)]
struct Gate {
    coefficients: [F; 8],
    previous: bool,
    next: bool,
    select: bool,
}

impl Gate {
    fn fixed_values(self) -> [F; EXTRA_FIXED] {
        let mut result = [F::ZERO; EXTRA_FIXED];
        result[..8].copy_from_slice(&self.coefficients);
        result[8] = F(u64::from(self.previous));
        result[9] = F(u64::from(self.next));
        result[10] = F(u64::from(self.select));
        result
    }
}

fn field(value: i64) -> F {
    let magnitude = F(value.unsigned_abs());
    if value < 0 {
        F::ZERO.sub(magnitude)
    } else {
        magnitude
    }
}

fn cell(expr: ByteExpressionV1) -> CopyCellV1 {
    match expr {
        ByteExpressionV1::Variable(v) => CopyCellV1::Variable(v),
        ByteExpressionV1::Constant(c) => CopyCellV1::Constant(c),
    }
}

include!("../shared_note_hash_trace.rs");
define_note_air_hash_trace_v1! {
    error:AirError, role:HashRole, fixed_row:PrivateNoteFixedRowV1,
    base_width:BASE,copy_width:PRIVATE_NOTE_COPY_WIDTH_V1,sha_bits_per_group:PRIVATE_NOTE_SHA_BITS_PER_GROUP_V1,
}

#[path = "arithmetic.rs"]
mod arithmetic;
use arithmetic::Bytes;

/// Direct row counts for disjoint integer primitives and inclusive counts for
/// compound operations. Only the measurement build retains these counters.
#[cfg(test)]
#[derive(Default)]
pub(super) struct ArithmeticRowCounts {
    pub(super) product: usize,
    pub(super) subtraction: usize,
    pub(super) equality: usize,
    pub(super) select: usize,
    pub(super) division_inclusive: usize,
    pub(super) minimum_inclusive: usize,
}

struct TraceBuilderV1<'a> {
    statement: &'a PrivateSwapStatementV1,
    assignment: Vec<u8>,
    rows: Vec<Vec<F>>,
    fixed_rows: Vec<PrivateNoteFixedRowV1>,
    copy_cells: Vec<[CopyCellV1; 8]>,
    gates: Vec<(usize, Gate)>,
    hash_invocation_count: usize,
    counts: BTreeMap<&'static str, usize>,
    #[cfg(test)]
    arithmetic_rows: ArithmeticRowCounts,
}

pub(super) struct Compiled {
    pub(super) rows: Vec<Vec<F>>,
    pub(super) schedule: NoteCopyScheduleV1,
    fixed_rows: Vec<PrivateNoteFixedRowV1>,
    gates: Vec<(usize, Gate)>,
    #[cfg(test)]
    pub(super) counts: BTreeMap<&'static str, usize>,
    #[cfg(test)]
    pub(super) arithmetic_rows: ArithmeticRowCounts,
}

impl Compiled {
    pub(super) fn fixed_columns(&self) -> Result<Vec<Vec<F>>, ProofManagedNoteStarkErrorV1> {
        let mut fixed =
            crate::privacy_engines::ivm_private_note::stark::profile_fixed_columns_from_rows_v1(
                &self.fixed_rows,
                &[0; 32],
                [0; 16],
            )?;
        let offset = fixed.len();
        fixed.extend((0..EXTRA_FIXED).map(|_| vec![F::ZERO; SIZE]));
        for &(r, g) in &self.gates {
            for (i, c) in g.fixed_values().into_iter().enumerate() {
                fixed[offset + i][r] = c;
            }
        }
        Ok(fixed)
    }

    pub(super) fn columns(&self) -> Vec<Vec<F>> {
        (0..BASE)
            .map(|c| self.rows.iter().map(|row| row[c]).collect())
            .collect()
    }
}

impl TraceBuilderV1<'_> {
    fn new(statement: &PrivateSwapStatementV1) -> TraceBuilderV1<'_> {
        TraceBuilderV1 {
            statement,
            assignment: vec![],
            rows: vec![],
            fixed_rows: vec![],
            copy_cells: vec![],
            gates: vec![],
            hash_invocation_count: 0,
            counts: BTreeMap::new(),
            #[cfg(test)]
            arithmetic_rows: ArithmeticRowCounts::default(),
        }
    }

    // Statement comparisons belong to verifier-fixed cells. Emit a trace even
    // for inconsistent public claims so the same builder can audit its AIR.
    fn check_assignments(&self) -> bool {
        false
    }

    fn check_invocation(&self, (): (), message: &[u8], digest: [u8; 32]) -> Result<(), AirError> {
        if <[u8; 32]>::from(Sha256::digest(message)) != digest {
            return Err(AirError::Sha256);
        }
        Ok(())
    }

    fn push_gate(
        &mut self,
        gate: Gate,
        cells: [CopyCellV1; 8],
        row: Vec<F>,
    ) -> Result<(), AirError> {
        self.gates.push((self.rows.len(), gate));
        self.push_row(PrivateNoteFixedRowV1::Padding, cells, row)
    }

    fn secret<const N: usize>(&mut self, bytes: [u8; N]) -> Bytes {
        variables_as_expressions(&self.allocate_bytes(bytes))
    }

    fn hash(
        &mut self,
        message: Bytes,
        expected: Option<[u8; 32]>,
        category: &'static str,
    ) -> Result<Bytes, AirError> {
        let raw = message
            .iter()
            .map(|b| b.value(&self.assignment))
            .collect::<Result<Vec<_>, _>>()?;
        let vars = self.allocate_bytes(Sha256::digest(&raw).into());
        let start = self.rows.len();
        self.push_hash((), message, vars, expected)?;
        *self.counts.entry(category).or_default() += self.rows.len() - start;
        Ok(variables_as_expressions(&vars))
    }

    fn note(
        &mut self,
        n: Option<&PrivateNotePlaintextV1>,
        slot: PrivateSwapSlotV1,
    ) -> Result<(Bytes, Bytes), AirError> {
        let mut value = self.secret(n.map_or(0, |v| v.value).to_be_bytes());
        let authority = self.secret(n.map_or([0; 32], |v| v.spending_authority));
        let rho = self.secret(n.map_or([0; 32], |v| v.rho));
        let blind = self.secret(n.map_or([0; 32], |v| v.blinding));
        let memo = self.secret(n.map_or([0; 32], |v| v.memo_digest));
        self.equal_bytes(&memo, &constants_as_expressions(&slot.memo))?;
        for material in [&authority, &rho, &blind] {
            self.positive(material)?;
        }
        let frame = frame_expressions_v1(
            NOTE_COMMITMENT_DOMAIN_V1,
            &[value.clone(), authority.clone(), rho, blind, memo],
        )?;
        self.hash(frame, Some(slot.commitment), "notes")?;
        value.reverse();
        Ok((value, authority))
    }

    fn order(
        &mut self,
        o: Option<&PrivateSwapOrderV1>,
        x: &Bytes,
        y: &Bytes,
        payee: &Bytes,
    ) -> Result<(), AirError> {
        let pool = self.secret(o.map_or([0; 32], |o| o.pool_id));
        let dir = self.secret([o.map_or(0, |o| direction_tag_v1(o.direction))]);
        let mut amount = self.secret(o.map_or(0, |o| o.amount_in).to_be_bytes());
        let mut min = self.secret(o.map_or(0, |o| o.min_out).to_be_bytes());
        let authority = self.secret(o.map_or([0; 32], |o| o.payee_authority));
        let expiry = self.secret(o.map_or(0, |o| o.expiry).to_be_bytes());
        let blind = self.secret(o.map_or([0; 32], |o| o.blind));
        let mut frame = constants_as_expressions(ORDER_DOMAIN_V1);
        for part in [&pool, &dir, &amount, &min, &authority, &expiry, &blind] {
            frame.extend_from_slice(part);
        }
        self.hash(frame, Some(self.statement.order_cm), "order")?;
        // The committed expiry bytes are the public expiry height.
        self.equal_bytes(
            &expiry,
            &constants_as_expressions(&self.statement.expiry_height.to_be_bytes()),
        )?;
        self.equal_bytes(&pool, &constants_as_expressions(&self.statement.pool_id))?;
        self.equal_bytes(
            &dir,
            &[ByteExpressionV1::Constant(direction_tag_v1(
                self.statement.direction,
            ))],
        )?;
        self.equal_bytes(&authority, payee)?;
        amount.reverse();
        min.reverse();
        self.equal_bytes(&amount, x)?;
        let below = self.less(y, &min)?;
        self.equal_bytes(&[below], &[])
    }

    fn leaf(
        &mut self,
        leaf: Option<&PrivateSwapLeafV1>,
    ) -> Result<(Bytes, Bytes, Bytes, Bytes), AirError> {
        let mut base = self.secret(leaf.map_or(0, |l| l.reserves.reserve_base).to_be_bytes());
        let mut quote = self.secret(leaf.map_or(0, |l| l.reserves.reserve_quote).to_be_bytes());
        let blind = self.secret(leaf.map_or([0; 32], |l| l.blind));
        let mut message = constants_as_expressions(LEAF_DOMAIN_V1);
        for bytes in [&base, &quote, &blind] {
            message.extend_from_slice(bytes);
        }
        let hash = self.hash(message, None, "bin leaves")?;
        base.reverse();
        quote.reverse();
        let (input, output) = match self.statement.direction {
            Direction::BaseIn => (base, quote),
            Direction::QuoteIn => (quote, base),
        };
        Ok((hash, input, output, blind))
    }

    fn node(
        &mut self,
        rank: u32,
        level: usize,
        hash: &Bytes,
        sibling: &Bytes,
    ) -> Result<Bytes, AirError> {
        let (left, right) = if (rank >> level) & 1 == 0 {
            (hash, sibling)
        } else {
            (sibling, hash)
        };
        let mut frame = constants_as_expressions(NODE_DOMAIN_V1);
        frame.push(ByteExpressionV1::Constant(level as u8));
        frame.extend_from_slice(left);
        frame.extend_from_slice(right);
        self.hash(frame, None, "Merkle nodes")
    }

    fn build(&mut self, witness: Option<&PrivateSwapWitnessV1>) -> Result<(), AirError> {
        let statement = self.statement;
        let (mut remaining, _) = self.note(witness.map(|w| &w.paying), statement.paying)?;
        let (y, authority) = self.note(witness.map(|w| &w.delivering), statement.delivering)?;
        self.positive(&y)?;
        self.order(witness.map(|w| &w.order), &remaining, &y, &authority)?;
        let mut root = constants_as_expressions(&statement.old_root);
        let mut unpaid = y;
        let visits = statement.visit_count().map_err(|_| AirError::Topology)?;
        for index in 0..visits {
            self.positive(&remaining)?;
            let rank = statement.rank_at(index).map_err(|_| AirError::Topology)?;
            let visit = witness.and_then(|w| w.visits.get(index));
            let (mut before, old_in, old_out, old_blind) = self.leaf(visit.map(|v| &v.old))?;
            let (mut after, new_in, new_out, new_blind) = self.leaf(visit.map(|v| &v.new))?;
            for level in 0..PRIVATE_SWAP_DEPTH_V1 {
                let sibling = self.secret(visit.map_or([0; 32], |v| v.path[level]));
                before = self.node(rank, level, &before, &sibling)?;
                after = self.node(rank, level, &after, &sibling)?;
            }
            self.equal_bytes(&before, &root)?;
            root = after;
            let first = self.rows.len();
            let (left, output, traded) = self.visit(
                rank,
                &remaining,
                (&old_in, &old_out),
                (&new_in, &new_out),
                visit.map_or(&[], |v| &v.steps),
            )?;
            *self
                .counts
                .entry("pricing and reserve arithmetic")
                .or_default() += self.rows.len() - first;
            let blind_less = self.less(&old_blind, &new_blind)?;
            let blind_greater = self.less(&new_blind, &old_blind)?;
            self.equation(&[(blind_less, 1), (blind_greater, 1), (traded, -1)])?;
            let (next_unpaid, borrow) = self.subtract(&unpaid, &output)?;
            self.equal_bytes(&[borrow], &[])?;
            unpaid = next_unpaid;
            remaining = left;
        }
        self.equal_bytes(&root, &constants_as_expressions(&statement.new_root))?;
        self.equal_bytes(&unpaid, &[])?;
        self.equal_bytes(&remaining, &[])?;
        Ok(())
    }
}

/// Compile both verifier-fixed topology and (when supplied) private values.
/// Witness values never select a fixed row kind, coefficient, or copy cycle.
pub(super) fn compile(
    statement: &PrivateSwapStatementV1,
    witness: Option<&PrivateSwapWitnessV1>,
) -> Result<Compiled, ProofManagedNoteStarkErrorV1> {
    statement
        .validate()
        .map_err(|_| ProofManagedNoteStarkErrorV1::InvalidProfile)?;
    if let Some(witness) = witness
        && Some(witness.visits.len()) != statement.visit_count().ok()
    {
        return Err(ProofManagedNoteStarkErrorV1::InvalidTrace);
    }
    let mut builder = TraceBuilderV1::new(statement);
    builder.build(witness)?;
    let other = builder.rows.len() - builder.counts.values().sum::<usize>();
    builder
        .counts
        .insert("bindings, comparisons and conservation", other);
    if builder.rows.len() > SIZE {
        return Err(ProofManagedNoteStarkErrorV1::Resource);
    }
    builder.rows.resize_with(SIZE, TraceBuilderV1::empty_row);
    builder
        .fixed_rows
        .resize(SIZE, PrivateNoteFixedRowV1::Padding);
    builder.copy_cells.resize(SIZE, [CopyCellV1::Inactive; 8]);
    let sigma = build_copy_sigma_v1(&builder.copy_cells)?;
    let policies = builder
        .copy_cells
        .into_iter()
        .map(|row| {
            row.map(|cell| match cell {
                CopyCellV1::Variable(_) => NoteCopyCellPolicyV1::Variable,
                CopyCellV1::Constant(v) => NoteCopyCellPolicyV1::Constant(v),
                CopyCellV1::Inactive => NoteCopyCellPolicyV1::Inactive,
            })
        })
        .collect();
    Ok(Compiled {
        rows: builder.rows,
        schedule: NoteCopyScheduleV1 { sigma, policies },
        fixed_rows: builder.fixed_rows,
        gates: builder.gates,
        #[cfg(test)]
        counts: builder.counts,
        #[cfg(test)]
        arithmetic_rows: builder.arithmetic_rows,
    })
}
