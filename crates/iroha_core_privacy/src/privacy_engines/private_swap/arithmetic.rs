//! Integer arithmetic over the shared range-checked byte copy cells.
//!
//! Numbers use little-endian bytes internally. Public coefficients are verifier
//! fixed. APX1 equations can span rows, with the last row forcing the sum to zero.

use super::*;
use iroha_private_swap_math::{DivisionWitness, U512};

pub(super) type Bytes = Vec<ByteExpressionV1>;
type Byte = ByteExpressionV1;
const ZERO: Byte = Byte::Constant(0);
const ONE: Byte = Byte::Constant(1);

fn digit(bytes: &[Byte], i: usize) -> Byte {
    bytes.get(i).copied().unwrap_or(ZERO)
}

fn little_bytes(mut value: U512) -> Vec<u8> {
    let mut bytes = Vec::new();
    while !value.is_zero() {
        let (q, r) = value.div_rem(&U512::from(256u32)).expect("nonzero radix");
        bytes.push(r.to_u128().expect("byte remainder") as u8);
        value = q;
    }
    bytes
}

impl TraceBuilderV1<'_> {
    fn scalar(&self, byte: Byte) -> u8 {
        byte.value(&self.assignment).expect("allocated byte")
    }

    fn assigned(&mut self, byte: u8) -> Byte {
        Byte::Variable(self.allocate_bytes([byte])[0])
    }

    fn integer(&self, bytes: &[Byte]) -> Result<U512, AirError> {
        bytes.iter().rev().try_fold(U512::ZERO, |value, &byte| {
            value
                .checked_mul(&U512::from(256u32))
                .and_then(|v| v.checked_add(&U512::from(u32::from(self.scalar(byte)))))
                .ok_or(AirError::Resource)
        })
    }

    fn number(&mut self, value: U512, width: usize) -> Result<Bytes, AirError> {
        let mut bytes = little_bytes(value);
        if bytes.len() > width {
            return Err(AirError::Resource);
        }
        bytes.resize(width, 0);
        Ok(bytes.into_iter().map(|b| self.assigned(b)).collect())
    }

    /// Sum the signed terms exactly across an eight-cell row boundary. Only
    /// the public term list determines row count and copy identities.
    pub(super) fn equation(&mut self, terms: &[(Byte, i64)]) -> Result<(), AirError> {
        let mut acc = F::ZERO;
        let pieces = terms.chunks(8);
        let count = pieces.len();
        for (i, chunk) in pieces.enumerate() {
            let mut gate = Gate::default();
            let mut cells = [CopyCellV1::Inactive; 8];
            let mut row = Self::empty_row();
            row[ACC] = acc;
            gate.previous = i != 0;
            gate.next = i + 1 < count;
            for (j, &(byte, coefficient)) in chunk.iter().enumerate() {
                gate.coefficients[j] = field(coefficient);
                cells[j] = cell(byte);
                acc = acc.add(gate.coefficients[j].mul(F(u64::from(self.scalar(byte)))));
            }
            self.push_gate(gate, cells, row)?;
        }
        Ok(())
    }

    pub(super) fn equal_bytes(&mut self, a: &[Byte], b: &[Byte]) -> Result<(), AirError> {
        #[cfg(test)]
        let first_row = self.rows.len();
        // Four big- or little-endian bytes in identical order compare injectively.
        for start in (0..a.len().max(b.len())).step_by(4) {
            let mut terms = Vec::new();
            for j in 0..4 {
                let weight = 1i64 << (8 * j);
                terms.extend([
                    (digit(a, start + j), weight),
                    (digit(b, start + j), -weight),
                ]);
            }
            self.equation(&terms)?;
        }
        #[cfg(test)]
        {
            self.arithmetic_rows.equality += self.rows.len() - first_row;
        }
        Ok(())
    }

    /// Subtraction modulo 2^(8*width), with the final borrow indicating a < b.
    /// Each successive borrow is 0 or 1 by induction from the digit equation.
    pub(super) fn subtract(&mut self, a: &[Byte], b: &[Byte]) -> Result<(Bytes, Byte), AirError> {
        #[cfg(test)]
        let first_row = self.rows.len();
        let mut result = Vec::new();
        let mut borrow = ZERO;
        let width = a.len().max(b.len());
        for offset in (0..width).step_by(2) {
            let n = (width - offset).min(2);
            let mut diff = -i64::from(self.scalar(borrow));
            let mut terms = vec![(borrow, -1)];
            for j in 0..n {
                let weight = 1i64 << (8 * j);
                let (left, right) = (digit(a, offset + j), digit(b, offset + j));
                diff += (i64::from(self.scalar(left)) - i64::from(self.scalar(right))) * weight;
                terms.extend([(left, weight), (right, -weight)]);
            }
            for j in 0..n {
                let byte = self.assigned((diff >> (8 * j)) as u8);
                result.push(byte);
                terms.push((byte, -(1i64 << (8 * j))));
            }
            borrow = self.assigned(u8::from(diff < 0));
            terms.push((borrow, 1i64 << (8 * n)));
            self.equation(&terms)?;
        }
        #[cfg(test)]
        {
            self.arithmetic_rows.subtraction += self.rows.len() - first_row;
        }
        Ok((result, borrow))
    }

    pub(super) fn less(&mut self, left: &[Byte], right: &[Byte]) -> Result<Byte, AirError> {
        Ok(self.subtract(left, right)?.1)
    }

    pub(super) fn positive(&mut self, a: &[Byte]) -> Result<(), AirError> {
        let bit = self.less(&[], a)?;
        self.equal_bytes(&[bit], &[ONE])
    }

    fn select(
        &mut self,
        bit: Byte,
        yes: &[Byte],
        no: &[Byte],
        width: usize,
    ) -> Result<Bytes, AirError> {
        #[cfg(test)]
        let first_row = self.rows.len();
        // High limbs of a selected wide input must also agree with the
        // zero-extension of the narrow output.
        let mut answer = Vec::new();
        for i in 0..width.max(yes.len()).max(no.len()) {
            let a = digit(yes, i);
            let b = digit(no, i);
            let out = if i < width {
                let v = self.assigned(self.scalar(if self.scalar(bit) == 1 { a } else { b }));
                answer.push(v);
                v
            } else {
                ZERO
            };
            let cells = [
                cell(bit),
                cell(a),
                cell(b),
                cell(out),
                CopyCellV1::Inactive,
                CopyCellV1::Inactive,
                CopyCellV1::Inactive,
                CopyCellV1::Inactive,
            ];
            self.push_gate(
                Gate {
                    select: true,
                    ..Gate::default()
                },
                cells,
                Self::empty_row(),
            )?;
        }
        #[cfg(test)]
        {
            self.arithmetic_rows.select += self.rows.len() - first_row;
        }
        Ok(answer)
    }

    fn minimum(&mut self, a: &[Byte], b: &[Byte], width: usize) -> Result<Bytes, AirError> {
        #[cfg(test)]
        let first_row = self.rows.len();
        let less = self.less(a, b)?;
        let minimum = self.select(less, a, b, width)?;
        #[cfg(test)]
        {
            self.arithmetic_rows.minimum_inclusive += self.rows.len() - first_row;
        }
        Ok(minimum)
    }

    /// Constrain x*c + add = out, including every high diagonal. At most 12
    /// public 16-bit digits contribute, each times a 16-bit private digit.
    /// Three byte carry cells provide 24 bits. Worst case each side is below
    /// 2^41, far below the Goldilocks prime. Both endpoint carries are zero.
    /// The largest LadderV1 constant is 10^56 (187 bits, 12 digits); a price
    /// is at most 20000 * 10^28 (108 bits, 7 digits). A wider constant is
    /// refused rather than split.
    fn product(
        &mut self,
        input: &[Byte],
        multiplier: U512,
        add: &[Byte],
        out: &[Byte],
    ) -> Result<(), AirError> {
        #[cfg(test)]
        let first_row = self.rows.len();
        let constant = little_bytes(multiplier);
        let factors: Vec<u16> = constant
            .chunks(2)
            .map(|pair| u16::from_le_bytes([pair[0], *pair.get(1).unwrap_or(&0)]))
            .collect();
        if factors.len() > 12 {
            return Err(AirError::Resource);
        }
        let digits = input.len().div_ceil(2);
        let columns = (digits + factors.len())
            .max(add.len().div_ceil(2))
            .max(out.len().div_ceil(2));
        let mut carry: Bytes = vec![];
        let mut value = 0u64;
        for i in 0..columns {
            let mut terms = Vec::new();
            for (j, &byte) in carry.iter().enumerate() {
                terms.push((byte, 1 << (8 * j)));
            }
            for (j, &factor) in factors.iter().enumerate() {
                if factor == 0 || j > i || i - j >= digits {
                    continue;
                }
                for k in 0..2 {
                    let byte = digit(input, 2 * (i - j) + k);
                    let weight = i64::from(factor) << (8 * k);
                    terms.push((byte, weight));
                    value += u64::from(self.scalar(byte)) * (weight as u64);
                }
            }
            for j in 0..2 {
                let weight = 1i64 << (8 * j);
                let added = digit(add, 2 * i + j);
                value += u64::from(self.scalar(added)) * (weight as u64);
                terms.extend([(added, weight), (digit(out, 2 * i + j), -weight)]);
            }
            value >>= 16;
            carry.clear();
            if i + 1 < columns {
                for j in 0..3 {
                    let byte = self.assigned((value >> (8 * j)) as u8);
                    carry.push(byte);
                    terms.push((byte, -(1i64 << (16 + 8 * j))));
                }
            }
            self.equation(&terms)?;
        }
        #[cfg(test)]
        {
            self.arithmetic_rows.product += self.rows.len() - first_row;
        }
        Ok(())
    }

    /// Floor or ceiling of x*m/c. The constants are the oracle's own dividend
    /// multiplier and divisor, so supplied remainders have the same units as
    /// the proof's remainder.
    fn division(
        &mut self,
        input: &[Byte],
        multiplier: U512,
        divisor: U512,
        width: usize,
        ceil: bool,
        step: Option<&DivisionWitness>,
    ) -> Result<Bytes, AirError> {
        #[cfg(test)]
        let first_row = self.rows.len();
        let product = self
            .integer(input)?
            .checked_mul(&multiplier)
            .ok_or(AirError::Resource)?;
        let (whole, rest) = product.div_rem(&divisor).ok_or(AirError::Topology)?;
        let (whole, rest) = step.map_or((whole, rest), |witness| {
            (witness.quotient, witness.remainder)
        });
        let cbytes = little_bytes(divisor);
        let quotient = self.number(whole, width)?;
        let remainder = self.number(rest, cbytes.len())?;
        let dividend = self.number(product, input.len() + little_bytes(multiplier).len())?;
        self.product(input, multiplier, &[], &dividend)?;
        self.product(&quotient, divisor, &remainder, &dividend)?;
        let valid = self.less(&remainder, &constants_as_expressions(&cbytes))?;
        self.equal_bytes(&[valid], &[ONE])?;
        let result = if ceil {
            let round = self.less(&[], &remainder)?;
            let rounded = self.number(
                whole
                    .checked_add(&U512::from(u32::from(self.scalar(round))))
                    .ok_or(AirError::Resource)?,
                width,
            )?;
            self.checked_difference(&rounded, &quotient, &[round])?;
            rounded
        } else {
            quotient
        };
        #[cfg(test)]
        {
            self.arithmetic_rows.division_inclusive += self.rows.len() - first_row;
        }
        Ok(result)
    }

    pub(super) fn checked_difference(
        &mut self,
        a: &[Byte],
        b: &[Byte],
        expected: &[Byte],
    ) -> Result<(), AirError> {
        let (diff, borrow) = self.subtract(a, b)?;
        self.equal_bytes(&[borrow], &[ZERO])?;
        self.equal_bytes(&diff, expected)
    }

    pub(super) fn visit(
        &mut self,
        rank: u32,
        remaining: &[Byte],
        old: (&[Byte], &[Byte]),
        new: (&[Byte], &[Byte]),
        steps: &[DivisionWitness],
    ) -> Result<(Bytes, Bytes, Byte), AirError> {
        use iroha_private_swap_math::{
            Direction, DivisionKind as Kind, ladder_public_constants_v1,
        };
        let config = &self.statement.config.ladder;
        let direction = self.statement.direction;
        // The whole price is public: the geometric power, the reciprocal of a
        // negative id and its final rounding digit depend only on the step,
        // the first bin id and the public rank. The verifier recomputes them
        // natively, so they cost no rows.
        let constants =
            ladder_public_constants_v1(config, rank, direction).map_err(|_| AirError::Topology)?;
        if constants.price_scale != 28 || constants.price_numerator != constants.p_28 {
            return Err(AirError::Topology);
        }
        let scale = match direction {
            Direction::BaseIn => config.quote_scale,
            Direction::QuoteIn => config.base_scale,
        };
        let output_scale_factor =
            U512::checked_pow10(u32::from(scale)).ok_or(AirError::Resource)?;
        let mul = |a: U512, b: U512| a.checked_mul(&b).ok_or(AirError::Resource);
        // Exactly the oracle's reduced operands, so a supplied remainder has
        // the proof's units: OutputFromNet is N * P / (D * t_out) for base
        // input and N * 10^s_out / P for quote input. NetForAvailable swaps
        // the two constants.
        let (price_mul, price_div) = match direction {
            Direction::BaseIn => (constants.p_28, mul(constants.d, constants.t_out)?),
            Direction::QuoteIn => (output_scale_factor, constants.p_28),
        };
        let net_multiplier = mul(constants.t_in, constants.h)?;
        let step = |kind, n| steps.iter().filter(|s| s.kind == kind).nth(n);
        let net = self.division(
            remaining,
            net_multiplier,
            constants.m,
            28,
            false,
            step(Kind::NetFromGross, 0),
        )?;
        let first = self.division(
            &net,
            price_mul,
            price_div,
            30,
            false,
            step(Kind::OutputFromNet, 0),
        )?;
        let (old_in, old_out) = old;
        let (new_in, new_out) = new;
        let exceeds = self.less(old_out, &first)?;
        let liquid = self.less(&[], old_out)?;
        let inverse = self.select(exceeds, &[liquid], &[], 1)?[0];
        let available = self.select(inverse, old_out, &[], 16)?;
        let net_needed = self.division(
            &available,
            price_div,
            price_mul,
            30,
            true,
            step(Kind::NetForAvailable, 0),
        )?;
        let gross_needed = self.division(
            &net_needed,
            constants.m,
            constants.h,
            32,
            true,
            step(Kind::GrossFromNet, 0),
        )?;
        let gross = self.division(
            &gross_needed,
            U512::ONE,
            constants.t_in,
            32,
            true,
            step(Kind::GrossToInputScale, 0),
        )?;
        let clipped = self.minimum(remaining, &gross, 16)?;
        let gross_input = self.select(inverse, &clipped, remaining, 16)?;
        let net = self.division(
            &gross_input,
            net_multiplier,
            constants.m,
            28,
            false,
            step(Kind::NetFromGross, 1).or_else(|| step(Kind::NetFromGross, 0)),
        )?;
        let second = self.division(
            &net,
            price_mul,
            price_div,
            30,
            false,
            step(Kind::OutputFromNet, 1).or_else(|| step(Kind::OutputFromNet, 0)),
        )?;
        let output = self.minimum(&second, old_out, 16)?;
        let traded = self.less(&[], &output)?;
        // Since F(0)=0, positive Y implies positive U.
        let used = self.select(traded, &gross_input, &[], 16)?;
        self.checked_difference(new_in, old_in, &used)?;
        self.checked_difference(old_out, new_out, &output)?;
        let (left, borrow) = self.subtract(remaining, &used)?;
        self.equal_bytes(&[borrow], &[ZERO])?;
        Ok((left, output, traded))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::privacy_engines::{
        private_swap::{relation::tests::fixture_v1, stark::arithmetic_residue},
        proof_managed_note_stark::{
            NOTE_COPY_AUX_WIDTH_V1, NOTE_COPY_FIXED_WIDTH_V1, NoteCopyChallengesV1,
            NoteCopyLaneChallengesV1, note_copy_constraint_residues_v1,
        },
        transparent_stark::GOLDILOCKS_MODULUS_V1,
    };
    use iroha_private_swap_math::{Direction, DivisionKind, Rounding};

    fn gates_hold(b: &TraceBuilderV1<'_>) -> bool {
        b.gates.iter().all(|&(r, gate)| {
            arithmetic_residue(
                &b.rows[r],
                &b.rows[(r + 1) % b.rows.len()],
                &gate.fixed_values(),
            ) == F::ZERO
        })
    }

    #[test]
    fn division_requires_the_unique_euclidean_remainder() {
        let (s, _) = fixture_v1(Direction::BaseIn, 1);
        for (x, q, r, valid) in [
            (11u32, 3u32, 2u32, true),
            (11, 2, 5, false),
            (12, 3, 3, false),
            (11, 4, 2, false),
        ] {
            let mut builder = TraceBuilderV1::new(&s);
            let mut step = DivisionWitness::compute(
                DivisionKind::NetFromGross,
                Rounding::Floor,
                U512::from(x),
                U512::from(3u32),
            )
            .unwrap();
            step.quotient = U512::from(q);
            step.remainder = U512::from(r);
            let x = builder.number(U512::from(x), 1).unwrap();
            builder
                .division(&x, U512::ONE, U512::from(3u32), 1, false, Some(&step))
                .unwrap();
            assert_eq!(gates_hold(&builder), valid);
        }
    }

    #[test]
    fn product_constrains_every_diagonal_and_carry_byte() {
        let (s, _) = fixture_v1(Direction::BaseIn, 1);
        let mut b = TraceBuilderV1::new(&s);
        let x = b.number(U512::from(u128::MAX), 16).unwrap();
        // All twelve public radix digits are 65535. The largest middle
        // diagonal also exercises carries beyond a single u16.
        let constant = b.integer(&vec![Byte::Constant(255); 24]).unwrap();
        let product = constant.checked_mul(&U512::from(u128::MAX)).unwrap();
        let out = b.number(product, 40).unwrap();
        let first_carry = b.assignment.len();
        b.product(&x, constant, &[], &out).unwrap();
        assert!(gates_hold(&b));
        for (row, cells) in b.rows.iter_mut().zip(&b.copy_cells) {
            for (col, c) in cells.iter().enumerate() {
                if *c == CopyCellV1::Variable(ByteVariableV1(first_carry + 2)) {
                    row[col] = F(256);
                }
            }
        }
        assert!(!gates_hold(&b));
    }

    #[test]
    fn byte_range_and_integer_product_reject_field_aliases() {
        let (s, _) = fixture_v1(Direction::QuoteIn, 1);
        let mut b = TraceBuilderV1::new(&s);
        let p = b.number(U512::from(GOLDILOCKS_MODULUS_V1), 8).unwrap();
        b.product(&p, U512::ONE, &[], &[ZERO; 8]).unwrap();
        assert!(
            !gates_hold(&b),
            "p times one and zero are distinct integers"
        );
        // Give the range constraint the low eight bits a dishonest prover
        // might supply for 256. Inspect the byte-packing residual itself.
        let mut base = [F::ZERO; 8];
        base[0] = F(256);
        let aux = vec![F::ZERO; NOTE_COPY_AUX_WIDTH_V1];
        let fixed = vec![F::ZERO; NOTE_COPY_FIXED_WIDTH_V1];
        let copy = NoteCopyChallengesV1 {
            lanes: [NoteCopyLaneChallengesV1 {
                beta: F(3),
                gamma: F(7),
            }; 3],
        };
        let residues = note_copy_constraint_residues_v1(&base, &aux, &aux, &fixed, copy).unwrap();
        assert_ne!(residues[8], F::ZERO);
    }
}
