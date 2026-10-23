//! Exact fixed schedule shared by the carbine native adapter and CPU checks.
//!
//! The verifier compiles local equations and every canonical ray microcycle;
//! it never evaluates witness programs or replays World. Ray and local programs
//! are interned by full structural equality, never by sample output equality.
use super::*;
use crate::execution_proofs::{arena_staged_hit_air as hit, integer_air::PackedIntegerAirV1};

pub(super) const TRACE_LOG: u8 = 13;
pub(super) const TRACE_SIZE: usize = 1 << TRACE_LOG;

pub(super) struct Compiled {
    pub(super) packed: PackedIntegerAirV1,
    inputs: Vec<[Value; hit::CARRY]>,
    outputs: Vec<[Value; hit::CARRY]>,
    pub(super) fixed: Vec<Vec<i64>>,
    pub(super) schedule: Vec<usize>,
    pub(super) logical_widths: Vec<usize>,
    pub(super) operand_width: usize,
    pub(super) selectors: usize,
    pub(super) fixed_width: usize,
    pub(super) local_rows: usize,
    pub(super) ray_ranges: Vec<std::ops::Range<usize>>,
    pub(super) active_rows: usize,
    pub(super) pad: usize,
}
impl Compiled {
    pub(super) fn new(request: &Request, statement: &CarbineStatement) -> Result<Self> {
        let relation = relation(request, statement)?;
        if relation.rays.len() != 4 {
            return Err("carbine requires four ordered rays");
        }
        let operand_width = relation
            .rows
            .iter()
            .map(|r| r.fixed.len())
            .max()
            .unwrap_or(0)
            .max(hit::FIXED);
        // Local fixed operands may use indices0..2. Separate lifecycle flags
        // prevent those values masquerading as FIRST/TRANSITION/FINAL selectors.
        let selectors = operand_width + 3;
        let mut programs: Vec<IntegerAirV1> = Vec::new();
        let mut inputs = Vec::new();
        let mut outputs = Vec::new();
        let mut ray_programs = [[0; hit::STAGES]; 2];
        for (slot, stages) in ray_programs.iter_mut().enumerate() {
            for (stage, selected) in stages.iter_mut().enumerate() {
                let (air, input, output) = hit::stage_program(stage, slot);
                *selected = if let Some(i) = programs
                    .iter()
                    .enumerate()
                    .position(|(i, p)| *p == air && inputs[i] == input && outputs[i] == output)
                {
                    i
                } else {
                    programs.push(air);
                    inputs.push(input);
                    outputs.push(output);
                    programs.len() - 1
                };
            }
        }
        let ray_program_count = programs.len();
        let local_rows = relation.rows.len();
        let mut schedule = Vec::new();
        let mut fixed = Vec::new();
        for row in relation.rows {
            let stage = if let Some(i) = programs[ray_program_count..]
                .iter()
                .position(|p| *p == row.air)
            {
                ray_program_count + i
            } else {
                programs.push(row.air);
                programs.len() - 1
            };
            schedule.push(stage);
            let mut values = row.fixed;
            values.resize(selectors, 0);
            fixed.push(values);
        }
        let mut ray_ranges = Vec::new();
        for (ray_index, ray) in relation.rays.into_iter().enumerate() {
            let start = schedule.len();
            let rows = ray.graph.minimum_rows();
            // Bounds/shape validation only; this does not derive any hit.
            ray.graph.fixed_row(&ray.snapshot, ray.expected, 0, rows)?;
            for row in 0..rows {
                let mut values = ray
                    .graph
                    .fixed_values(&ray.snapshot, ray.expected, row, rows);
                let stage = ray
                    .graph
                    .schedule()
                    .get(row)
                    .map_or(hit::STAGES - 1, |x| x.0);
                let flags = [
                    values[hit::FIRST],
                    values[hit::TRANSITION],
                    values[hit::FINAL],
                ];
                values.resize(selectors, 0);
                values[operand_width..selectors].copy_from_slice(&flags);
                schedule.push(ray_programs[ray_index % 2][stage]);
                fixed.push(values);
            }
            ray_ranges.push(start..schedule.len());
        }
        let active_rows = schedule.len();
        if active_rows >= TRACE_SIZE {
            return Err("carbine schedule exceeds fixed trace");
        }
        let pad = programs.len();
        programs.push(IntegerAirV1::default());
        let fixed_width = selectors + programs.len();
        let logical_widths = programs.iter().map(IntegerAirV1::width).collect();
        let packed = PackedIntegerAirV1::new(programs);
        schedule.resize(TRACE_SIZE, pad);
        fixed.resize_with(TRACE_SIZE, Vec::new);
        for (values, stage) in fixed.iter_mut().zip(&schedule) {
            values.resize(fixed_width, 0);
            values[selectors + stage] = 1;
        }
        Ok(Self {
            packed,
            inputs,
            outputs,
            fixed,
            schedule,
            logical_widths,
            operand_width,
            selectors,
            fixed_width,
            local_rows,
            ray_ranges,
            active_rows,
            pad,
        })
    }
    pub(super) fn width(&self) -> usize {
        hit::CARRY + self.packed.width()
    }
    pub(super) fn constraint_count(&self) -> usize {
        self.packed.fixed_selector_constraint_count()
            + hit::CARRY * (self.inputs.len() + 3)
            + 3
            + self.packed.width()
    }
    /// Prover-only trace generation. Verification calls new and residues only.
    pub(super) fn witness(&self) -> Vec<Vec<F>> {
        let mut trace = Vec::with_capacity(TRACE_SIZE);
        let mut carry = [0; hit::CARRY];
        for row in 0..TRACE_SIZE {
            let stage = self.schedule[row];
            let fixed = &self.fixed[row];
            let ray = stage < self.inputs.len();
            if !ray {
                carry = [0; hit::CARRY];
            }
            if fixed[self.operand_width + hit::FIRST] != 0 {
                carry = [0; hit::CARRY];
                carry[25] = (1 << 20) + 1;
            }
            let bank = self
                .packed
                .witness(stage, if ray { &carry } else { &[] }, fixed);
            let mut values = carry.iter().copied().map(field).collect::<Vec<_>>();
            values.extend(bank.iter().copied().map(field));
            trace.push(values);
            if ray {
                for (i, value) in carry.iter_mut().enumerate() {
                    *value = self
                        .packed
                        .read_integer(stage, self.outputs[stage][i], &bank, fixed);
                }
            }
        }
        trace
    }
    pub(super) fn residues(&self, current: &[F], next: &[F], fixed: &[F]) -> Vec<F> {
        let bank = &current[hit::CARRY..];
        let gates = &fixed[self.selectors..];
        // Packed digit polynomials remain ungated quartics. All selector-gated
        // arithmetic and carry equations retain the unchanged degree-four cap.
        let mut out = self.packed.fixed_selector_residues(bank, fixed, gates);
        let normal = gates[self.inputs.len()..]
            .iter()
            .fold(F::ZERO, |a, b| a.add(*b));
        for i in 0..hit::CARRY {
            let mut expected = F::ZERO;
            for (stage, (inputs, outputs)) in self.inputs.iter().zip(&self.outputs).enumerate() {
                let input = self.packed.read(stage, inputs[i], bank, fixed);
                out.push(gates[stage].mul(input.sub(current[i])));
                let output = self.packed.read(stage, outputs[i], bank, fixed);
                expected = expected.add(gates[stage].mul(output));
            }
            out.push(fixed[self.operand_width + hit::TRANSITION].mul(next[i].sub(expected)));
            out.push(
                fixed[self.operand_width + hit::FIRST].mul(current[i].sub(if i == 25 {
                    field((1 << 20) + 1)
                } else {
                    F::ZERO
                })),
            );
            out.push(normal.mul(current[i]));
        }
        for (i, claim) in [26, 27, 28]
            .into_iter()
            .zip(&fixed[hit::FIXED - 3..hit::FIXED])
        {
            out.push(fixed[self.operand_width + hit::FINAL].mul(current[i].sub(*claim)));
        }
        out.extend(bank.iter().map(|v| gates[self.pad].mul(*v)));
        out
    }
}

fn boundary_values(boundary: &Boundary) -> Vec<i64> {
    let mut out = boundary.globals.to_vec();
    for p in boundary.players {
        out.extend(p);
    }
    for a in boundary.accounts {
        out.extend(a.map(i64::from));
    }
    out.push(boundary.history.len() as i64);
    for h in &boundary.history {
        out.extend(h.map(i64::from));
    }
    out
}
fn controls_values(controls: &[[[u8; 8]; 2]; 2]) -> Vec<i64> {
    controls
        .iter()
        .flatten()
        .flatten()
        .copied()
        .map(i64::from)
        .collect()
}
/// Exact length-framed transcript operands, not a new external wire codec.
/// Every identity/account limb is retained without base-field reduction.
pub(super) fn public_values(request: &Request, statement: &CarbineStatement) -> Result<Vec<u8>> {
    let s = &statement.transition;
    let mut groups = vec![
        identity_values(&request.identity)?,
        controls_values(&request.controls),
        boundary_values(&request.incoming),
        identity_values(&s.identity)?,
        controls_values(&s.controls),
    ];
    groups.extend(s.boundaries.iter().map(boundary_values));
    for claim in s.claims.iter().flatten() {
        let mut values = claim.decoded.to_vec();
        values.extend(claim.trig);
        values.extend(claim.scalar);
        values.extend(claim.delta);
        for blocked in &claim.blocked {
            values.push(blocked.len() as i64);
            values.extend(blocked);
        }
        values.push(claim.after_x);
        groups.push(values);
    }
    for combat in &statement.combat {
        for gather in combat.gather {
            groups.push(gather.to_vec());
        }
        for hit in combat.hits {
            groups.push(vec![
                i64::from(hit.kind),
                i64::from(hit.identity),
                hit.fraction_q20,
            ]);
        }
        for contact in combat.contacts {
            groups.push(contact.into_iter().flatten().collect());
        }
        groups.push(combat.dealt.to_vec());
    }
    groups.push(statement.final_death.lethal.to_vec());
    groups.push(statement.final_death.killer.to_vec());
    for stage in statement.final_death.accounts {
        groups.push(stage.into_iter().flatten().map(i64::from).collect());
    }
    groups.push(
        statement
            .final_death
            .awards
            .into_iter()
            .flatten()
            .map(i64::from)
            .collect(),
    );
    let mut bytes = Vec::new();
    bytes.extend((groups.len() as u64).to_le_bytes());
    for group in groups {
        bytes.extend((group.len() as u64).to_le_bytes());
        for value in group {
            bytes.extend(value.to_le_bytes());
        }
    }
    Ok(bytes)
}
#[cfg(test)]
#[path = "arena_carbine_stark_schedule_tests.rs"]
pub(super) mod tests;
