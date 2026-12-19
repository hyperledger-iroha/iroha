//! Canonical public verifier-program transport. Private witness arrays and
//! witness-producing closures are never part of this artifact.
use super::*;

const MAX_PROGRAM_BYTES: usize = 128 * 1024 * 1024;
#[path = "compact_program.rs"]
mod compact;

#[derive(norito::NoritoSerialize, norito::NoritoDeserialize, norito::NoritoSchema)]
#[norito_schema(name = "iroha.research.kagemusha_spartan.PublicProgramPayload.v3")]
struct PublicProgram {
    version: u16,
    side: u8,
    modulus_minus_one: [u8; 32],
    geometry: [u32; 12],
    challenges: u32,
    degrees: [u32; 2],
    inputs: u32,
    // Norito's canonical Vec<u8> representation is a bounded raw byte blob.
    // Nested arrays would frame every scalar byte separately (over 9x larger).
    // Instructions use opcode-local differential byte planes. Field records
    // use exact canonical 32-byte representations.
    operations: Vec<u8>,
    constants: Vec<u8>,
    outputs: [u32; 3],
    // Maximal alternating zero/literal runs: tag u8, count u32 LE, then
    // count canonical nonzero fields for literal tag 1 (zero tag 0 has none).
    // Common layout padding otherwise dwarfs the actual public constants.
    fixed: Vec<u8>,
    late: Vec<[u32; 4]>,
    link: Vec<[u32; 2]>,
}

/// Formal degree propagation over a matrix-evaluation tape. Inputs are `r_x`
/// (`sx`), `r_y` (`sz`), then the LogUp challenges alpha and beta (when the
/// program has them). Every output `A, B, C` must be multilinear in `r_x` and
/// `r_y` and of at most the declared degrees in alpha and beta: the sumcheck
/// round degrees, the matrix fold's `deg q` and the soundness bounds all use
/// exactly those degrees, so a declaration is checked, never trusted. Formal
/// degrees (max under addition, sum under multiplication) bound the real ones.
#[cfg(test)]
fn check_tape_degrees(
    ops: &[Op],
    inputs: usize,
    layout: (usize, usize, usize),
    outputs: [u32; 3],
    declared: (usize, usize),
) -> Result<(), String> {
    for (i, op) in ops.iter().enumerate() {
        let (src, k) = operands(*op);
        if src[..k].iter().any(|&a| a as usize >= inputs + i) {
            return Err("matrix tape forward operand".into());
        }
    }
    if outputs.iter().any(|&o| o as usize >= inputs + ops.len()) {
        return Err("matrix tape output bound".into());
    }
    check_register_degrees(&Regs::of(inputs, ops, outputs), layout, declared)
}

/// Check formal degrees over the physical register stream, including aliased writes.
fn check_register_degrees(
    regs: &Regs,
    (sx, sz, challenges): (usize, usize, usize),
    declared: (usize, usize),
) -> Result<(), String> {
    let vars = regs.inputs.len();
    if vars != sx + sz + challenges || challenges > 2 {
        return Err("matrix tape input layout".into());
    }
    let cells = regs
        .count
        .checked_mul(vars)
        .filter(|&n| n <= MAX_PROGRAM_BYTES)
        .ok_or("matrix tape degree table bound")?;
    // All current wallet layouts fit. Keep the bytewise check for wider
    // coordinate sets, for small layouts where it takes less memory, and for
    // reporting the exact coordinate and degree of a rejected program.
    if sx + sz < u64::BITS as usize
        && vars >= size_of::<MultilinearDegrees>()
        && multilinear_degrees_fit(regs, sx + sz, declared)
    {
        return Ok(());
    }
    check_byte_degrees(regs, sx, sz, declared, cells)
}

#[derive(Clone, Copy, Default)]
struct MultilinearDegrees {
    /// Bits 0..63 indicate coordinate dependence. The high bit means at least
    /// one coordinate has formal degree greater than one.
    support: u64,
    challenge: [u8; 2],
}

fn multilinear_degrees_fit(regs: &Regs, coordinates: usize, declared: (usize, usize)) -> bool {
    const NONLINEAR: u64 = 1 << 63;
    let mut degree = vec![MultilinearDegrees::default(); regs.count];
    for (i, &r) in regs.inputs.iter().enumerate() {
        if i < coordinates {
            degree[r as usize].support = 1 << i;
        } else {
            degree[r as usize].challenge[i - coordinates] = 1;
        }
    }
    for (op, dest) in regs.ops.iter() {
        degree[dest as usize] = match op {
            Op::Add(a, b) | Op::Sub(a, b) => {
                let (a, b) = (degree[a as usize], degree[b as usize]);
                MultilinearDegrees {
                    support: a.support | b.support,
                    challenge: std::array::from_fn(|i| a.challenge[i].max(b.challenge[i])),
                }
            }
            Op::Mul(a, b) => {
                let (a, b) = (degree[a as usize], degree[b as usize]);
                // Formal degrees add: a shared coordinate occurs twice, and
                // a nonlinear operand remains nonlinear. Dead slots do not
                // affect the result until a declared output uses them.
                let repeated = (a.support & b.support) != 0;
                MultilinearDegrees {
                    support: a.support | b.support | (u64::from(repeated) << 63),
                    challenge: std::array::from_fn(|i| {
                        a.challenge[i].saturating_add(b.challenge[i])
                    }),
                }
            }
            Op::Scale(a, _) => degree[a as usize],
            Op::Const(_) => MultilinearDegrees::default(),
        };
    }
    regs.out.iter().all(|&out| {
        let d = degree[out as usize];
        d.support & NONLINEAR == 0
            && usize::from(d.challenge[0]) <= declared.0
            && usize::from(d.challenge[1]) <= declared.1
    })
}

fn check_byte_degrees(
    regs: &Regs,
    sx: usize,
    sz: usize,
    declared: (usize, usize),
    cells: usize,
) -> Result<(), String> {
    let vars = regs.inputs.len();
    // Every bound checked below is at most 128, so saturation can only make
    // a refusal certain.
    let mut degree = vec![0u8; cells];
    for (v, &r) in regs.inputs.iter().enumerate() {
        degree[r as usize * vars + v] = 1;
    }
    let row = |r: Slot| r as usize * vars..(r as usize + 1) * vars;
    let mut next = vec![0u8; vars];
    for (op, d) in regs.ops.iter() {
        match op {
            Op::Add(a, b) | Op::Sub(a, b) => {
                for ((n, x), y) in next.iter_mut().zip(&degree[row(a)]).zip(&degree[row(b)]) {
                    *n = (*x).max(*y);
                }
            }
            Op::Mul(a, b) => {
                for ((n, x), y) in next.iter_mut().zip(&degree[row(a)]).zip(&degree[row(b)]) {
                    *n = x.saturating_add(*y);
                }
            }
            Op::Scale(a, _) => next.copy_from_slice(&degree[row(a)]),
            Op::Const(_) => next.fill(0),
        }
        degree[row(d)].copy_from_slice(&next);
    }
    let bound = |v: usize| {
        if v < sx + sz {
            1
        } else if v == sx + sz {
            declared.0
        } else {
            declared.1
        }
    };
    for (k, out) in regs.out.into_iter().enumerate() {
        let degrees = &degree[row(out)];
        if let Some(v) = (0..vars).find(|&v| degrees[v] as usize > bound(v)) {
            let what = if v < sx {
                format!("r_x[{v}]")
            } else if v < sx + sz {
                format!("r_y[{}]", v - sx)
            } else if v == sx + sz {
                "alpha".into()
            } else {
                "beta".into()
            };
            return Err(format!(
                "matrix tape output {k} has formal degree {} in {what}, above its declared bound {}",
                degrees[v],
                bound(v)
            ));
        }
    }
    Ok(())
}

fn u32s<const N: usize>(v: [usize; N]) -> Result<[u32; N], String> {
    let mut out = [0; N];
    for (i, v) in v.into_iter().enumerate() {
        out[i] = v.try_into().map_err(|_| "program integer bound")?;
    }
    Ok(out)
}
fn pack_fields<F: Scalar>(values: &[F]) -> Result<Vec<u8>, String> {
    let length = values
        .len()
        .checked_mul(32)
        .ok_or("program field byte bound")?;
    if length > MAX_PROGRAM_BYTES {
        return Err("program field byte bound".into());
    }
    let mut bytes = Vec::with_capacity(length);
    for value in values {
        bytes.extend_from_slice(&value.to_repr());
    }
    Ok(bytes)
}
fn unpack_fields<F: Scalar>(bytes: &[u8]) -> Result<Vec<F>, String> {
    if !bytes.len().is_multiple_of(32) {
        return Err("partial program field".into());
    }
    bytes
        .chunks_exact(32)
        .map(|x| {
            Option::<F>::from(F::from_repr(x.try_into().expect("exact field record")))
                .ok_or_else(|| "noncanonical program field".to_string())
        })
        .collect()
}
fn fixed_field_bound(count: usize) -> Result<(), String> {
    if count.checked_mul(32).is_none_or(|n| n > MAX_PROGRAM_BYTES) {
        return Err("expanded fixed program field bound".into());
    }
    Ok(())
}
fn pack_fixed_fields<F: Scalar>(values: &FixedValues<F>) -> Result<Vec<u8>, String> {
    fixed_field_bound(values.len())?;
    let mut bytes = Vec::new();
    values.visit_runs::<String>(|count, literal| {
        bytes.push(u8::from(literal.is_some()));
        bytes.extend_from_slice(
            &u32::try_from(count)
                .map_err(|_| "fixed run bound")?
                .to_le_bytes(),
        );
        if let Some(literal) = literal {
            for value in literal {
                bytes.extend_from_slice(&value.to_repr());
            }
        }
        Ok(())
    })?;
    Ok(bytes)
}
fn unpack_fixed_fields<F: Scalar>(bytes: &[u8], count: usize) -> Result<FixedValues<F>, String> {
    fixed_field_bound(count)?;
    let mut fields = Vec::new();
    let mut spans = Vec::new();
    let mut expanded = 0;
    let mut at = 0;
    let mut previous = None;
    while at < bytes.len() {
        if bytes.len() - at < 5 {
            return Err("partial fixed program run".into());
        }
        let tag = bytes[at];
        let length = u32::from_le_bytes(bytes[at + 1..at + 5].try_into().unwrap()) as usize;
        at += 5;
        if tag > 1 || previous == Some(tag) || length == 0 || length > count - expanded {
            return Err("noncanonical fixed program run".into());
        }
        previous = Some(tag);
        if tag == 1 {
            let byte_count = length.checked_mul(32).ok_or("fixed literal byte bound")?;
            if byte_count > bytes.len() - at {
                return Err("partial fixed program literal".into());
            }
            spans.push(fixed_values::LiteralSpan {
                start: expanded,
                offset: fields.len(),
                len: length,
            });
            for value in bytes[at..at + byte_count].chunks_exact(32) {
                let field = Option::<F>::from(F::from_repr(value.try_into().unwrap()))
                    .ok_or("noncanonical fixed program field")?;
                if bool::from(field.is_zero()) {
                    return Err("zero in fixed literal run".into());
                }
                fields.push(field);
            }
            at += byte_count;
        }
        expanded += length;
    }
    if expanded != count {
        return Err("fixed program field count".into());
    }
    Ok(FixedValues::Runs {
        len: count,
        spans: spans.into_boxed_slice(),
        literals: fields.into_boxed_slice(),
    })
}
impl<F: Scalar> UniformCircuit<F> {
    /// Maximum ordinary fixed rows this canonical tape can expand at its column count.
    #[cfg(test)]
    pub(crate) fn max_exported_fixed_rows(&self) -> usize {
        (MAX_PROGRAM_BYTES / 32) / self.shape.cols()
    }

    /// Serialize only exact public verification instructions and constants.
    pub fn export_program(&self) -> Result<Vec<u8>, String> {
        let side = match self.shape.label {
            "P-uniform" => 1,
            "S-uniform" => 2,
            _ => return Err("only monetary program labels may be installed".into()),
        };
        self.encode_public_program(side)
    }

    /// Canonical encoding for comparing standalone relation programs in tests.
    /// Side zero identifies a standalone fixture and is rejected by both
    /// primary and secondary program import.
    #[cfg(test)]
    pub(crate) fn standalone_program_bytes(&self) -> Result<Vec<u8>, String> {
        self.encode_public_program(0)
    }

    fn encode_public_program(&self, side: u8) -> Result<Vec<u8>, String> {
        let tape = self.plan();
        let degrees = self.challenge_degrees();
        let inputs = u32::try_from(tape.inputs).map_err(|_| "program input count bound")?;
        let operations = compact::pack(inputs, || tape.slot_instructions())?;
        let value = PublicProgram {
            version: 3,
            side,
            modulus_minus_one: (-F::ONE).to_repr(),
            geometry: u32s([
                self.shape.sx,
                self.shape.row_bits,
                self.shape.col_bits,
                self.shape.k,
                self.io_len,
                self.p1_rows,
                self.pl_rows,
                self.p2_rows,
                self.fixed_rows,
                self.wallet_rows,
                self.wallet_io.unwrap_or(u32::MAX as usize),
                self.constraints,
            ])?,
            challenges: self.phase2_challenges() as u32,
            degrees: u32s([degrees.0, degrees.1])?,
            inputs,
            operations,
            constants: pack_fields(&tape.pool)?,
            outputs: tape.out,
            fixed: pack_fixed_fields(&self.fixed_values)?,
            late: self
                .late_io
                .iter()
                .map(|&(a, b, c, d)| u32s([a, b, c, d]))
                .collect::<Result<_, _>>()?,
            link: self
                .link_io
                .iter()
                .map(|&(a, b)| u32s([a, b]))
                .collect::<Result<_, _>>()?,
        };
        compact::encode(&value)
    }

    /// Decode a bounded verifier-only program. Its digest must subsequently be
    /// authenticated by the independent scheme-root manifest before use.
    pub fn import_program(bytes: &[u8], primary: bool) -> Result<Self, String> {
        Self::import_with_sumcheck_group::<3>(bytes, primary)
    }

    /// Read a four-variable tape when the producer profile independently selects
    /// that grouping. The caller must authenticate the resulting program digest.
    pub(crate) fn import_four_variable_program(
        bytes: &[u8],
        primary: bool,
    ) -> Result<Self, String> {
        Self::import_with_sumcheck_group::<4>(bytes, primary)
    }

    fn import_with_sumcheck_group<const GROUP: usize>(
        bytes: &[u8],
        primary: bool,
    ) -> Result<Self, String> {
        let mut p = compact::decode::<PublicProgram>(bytes)?;
        if p.version != 3
            || p.side != if primary { 1 } else { 2 }
            || p.modulus_minus_one != (-F::ONE).to_repr()
        {
            return Err("public program version/field/side".into());
        }
        let g = p.geometry.map(|v| v as usize);
        let [
            sx,
            row_bits,
            col_bits,
            k,
            io_len,
            p1_rows,
            pl_rows,
            p2_rows,
            fixed_rows,
            wallet_rows,
            wallet_io,
            constraints,
        ] = g;
        if !(1..=30).contains(&sx)
            || !(2..=18).contains(&row_bits)
            || !(9..=18).contains(&col_bits)
            || row_bits + col_bits > 30
            || k != GROUP
            || io_len != 64
            || !matches!(p.challenges, 0 | 2)
            || p.degrees[0] > 1
            || p.degrees[1] > 128
        {
            return Err("public program geometry".into());
        }
        let shape = Shape {
            label: if primary { "P-uniform" } else { "S-uniform" },
            sx,
            row_bits,
            col_bits,
            k,
        };
        let rows = shape.rows();
        if shape.tail_len() >= shape.cols() - crate::r1cs::MASK_COLS {
            return Err("public program IPA tail exceeds column capacity".into());
        }
        let phase_rows = p1_rows
            .checked_add(pl_rows)
            .and_then(|n| n.checked_add(p2_rows))
            .and_then(|n| n.checked_add(fixed_rows));
        if wallet_rows > fixed_rows
            || wallet_rows > 1
            || fixed_rows >= rows
            || phase_rows.is_none_or(|n| n > rows)
            || constraints > 1usize << sx
            || p.inputs as usize != sx + shape.sz() + p.challenges as usize
            || !p.constants.len().is_multiple_of(32)
        {
            return Err("public program phase layout".into());
        }
        if (wallet_rows == 0 && wallet_io != u32::MAX as usize)
            || (wallet_rows == 1 && wallet_io != crate::full::TABLE_IO)
        {
            return Err("public program wallet row".into());
        }
        let expected_link: Vec<usize> = if primary {
            vec![124, 125, 126, 127]
        } else {
            vec![124, 126]
        };
        if p.link.iter().map(|v| v[1] as usize).collect::<Vec<_>>() != expected_link
            || p.late.len() > 128
            || p.late
                .iter()
                .any(|v| v[0] >= 256 || expected_link.contains(&(v[0] as usize)))
        {
            return Err("public program IO ABI".into());
        }
        let mut distinct = std::collections::HashSet::new();
        if p.late.iter().any(|v| !distinct.insert(v[0])) {
            return Err("duplicate late program IO".into());
        }
        let pool = unpack_fields(&p.constants)?;
        drop(p.constants);
        let fixed_count = (fixed_rows - wallet_rows)
            .checked_mul(shape.cols())
            .ok_or("fixed program field count overflow")?;
        let fixed_values = unpack_fixed_fields(&p.fixed, fixed_count)?;
        drop(p.fixed);
        let ops = compact::unpack(p.inputs, pool.len(), &p.operations)?;
        // The planes stay with the installation, compressed: what restores
        // the register instructions when they have left memory.
        let stored = store_planes(&mut p.operations).map(|frame| (frame, p.operations.len()));
        drop(p.operations);
        let muls = ops.iter().filter(|op| matches!(op, Op::Mul(..))).count();
        let scales = ops.iter().filter(|op| matches!(op, Op::Scale(..))).count();
        if p.outputs
            .iter()
            .any(|v| *v as usize >= p.inputs as usize + ops.len())
        {
            return Err("public program output bound".into());
        }
        let regs = Regs::of(p.inputs as usize, &ops, p.outputs);
        drop(ops);
        // The declared LogUp degrees size the matrix fold's q and every bound
        // over it: derive the tape's real degrees instead of trusting them.
        check_register_degrees(
            &regs,
            (sx, shape.sz(), p.challenges as usize),
            (p.degrees[0] as usize, p.degrees[1] as usize),
        )?;
        let tape = Tape {
            inputs: p.inputs as usize,
            pool,
            word_scales: OnceLock::new(),
            out: p.outputs,
            muls,
            scales,
            regs,
        };
        // An installed program's tape is mounted: it can leave memory
        // between its uses.
        let mounted = super::mounted_tape::Mounted::new(tape, stored);
        let link_io_values: LinkIo<F> = Box::new(move |rho, r| {
            if primary {
                rho.chunks_exact(16)
                    .chain(r.chunks_exact(16))
                    .map(|b| F::from_u128(u128::from_le_bytes(b.try_into().unwrap())))
                    .collect()
            } else {
                [rho, r]
                    .into_iter()
                    .map(|b| {
                        let lo = u128::from_le_bytes(b[..16].try_into().unwrap());
                        let hi = u128::from_le_bytes(b[16..].try_into().unwrap());
                        F::from_u128(lo) + F::from(2).pow_vartime([128]) * F::from_u128(hi)
                    })
                    .collect()
            }
        });
        Ok(Self {
            verifier_only: Some((
                p.challenges as usize,
                (p.degrees[0] as usize, p.degrees[1] as usize),
            )),
            label: shape.label,
            arrays: vec![],
            packed: None,
            pi: vec![],
            counts: vec![],
            shape,
            io_len,
            constraints,
            product_masks: vec![],
            row_base: vec![],
            blocks: vec![],
            bounds: vec![],
            fixed_rows,
            fixed_values,
            wallet_rows,
            wallet_io: (wallet_rows != 0).then_some(wallet_io),
            phase2: vec![],
            lookup_arrays: vec![],
            tables: vec![],
            ch_rows: vec![],
            ch_fill: None,
            io_arrays: vec![],
            late_io: p
                .late
                .into_iter()
                .map(|v| (v[0] as usize, v[1] as usize, v[2] as usize, v[3] as usize))
                .collect(),
            exports: vec![],
            lookup_mask: HashMap::new(),
            lookup_mask_col: HashMap::new(),
            copy_exports: vec![],
            copy_imports: vec![],
            index_arrays: vec![],
            p1_rows,
            pl_rows,
            p2_rows,
            link_tables: vec![],
            link_fill: None,
            link_io: p
                .link
                .into_iter()
                .map(|v| (v[0] as usize, v[1] as usize))
                .collect(),
            link_io_values: Some(link_io_values),
            link_binding: None,
            rfield: vec![],
            moved: vec![],
            split_of: vec![],
            presence: vec![],
            gather: OnceLock::new(),
            symbolic: OnceLock::new(),
            readers: OnceLock::new(),
            m_plans: OnceLock::new(),
            plan: OnceLock::new(),
            mounted: Some(mounted),
        })
    }

    /// The program's matrix tape is multilinear in `r_x`, `r_y` and within
    /// its declared LogUp degrees (`check_tape_degrees`). Import checks this
    /// before building the program; native parameter admission checks every
    /// authenticated program again, however it was obtained.
    pub(crate) fn check_declared_degrees(&self) -> Result<(), String> {
        check_register_degrees(
            &self.plan().regs,
            (self.shape.sx, self.shape.sz(), self.phase2_challenges()),
            self.challenge_degrees(),
        )
    }

    /// The exact compiled matrix tape in its public-program form: the input
    /// layout, the instruction records `export_program` writes, the constant
    /// pool and the output slots. E4's cold-tape normalization
    /// (`bootstrap_discharge::ColdTape::normalize`) checks it again and
    /// derives the in-circuit evaluator from it; nothing here is trusted.
    pub(crate) fn matrix_tape_words(&self) -> crate::bootstrap_discharge::TapeWords<F> {
        let tape = self.plan();
        crate::bootstrap_discharge::TapeWords {
            layout: (self.shape.sx, self.shape.sz(), self.phase2_challenges()),
            inputs: tape.inputs,
            words: tape.slot_instructions().map(op_words).collect(),
            pool: tape.pool.clone(),
            outputs: tape.out,
        }
    }
}

/// zstd level of an installed tape's stored instructions: made once per
/// installation.
const STORED_LEVEL: i32 = 3;

/// Fold signed operand deltas after canonical import and compress these
/// process-local planes with a checksum. A tape that cannot be stored stays mounted.
pub(super) fn store_planes(planes: &mut [u8]) -> Option<Box<[u8]>> {
    compact::fold_stored_deltas(planes).ok()?;
    let mut encoder = zstd::bulk::Compressor::new(STORED_LEVEL).ok()?;
    encoder.include_checksum(true).ok()?;
    let mut frame = Vec::new();
    frame
        .try_reserve_exact(zstd::zstd_safe::compress_bound(planes.len()))
        .ok()?;
    encoder.compress_to_buffer(planes, &mut frame).ok()?;
    frame.shrink_to_fit();
    Some(frame.into_boxed_slice())
}

/// The register form of stored instruction planes, derived as import
/// derives it.
pub(super) fn restore_instructions(
    frame: &[u8],
    plane_bytes: usize,
    inputs: usize,
    constants: usize,
    outputs: [Slot; 3],
) -> Result<Regs, super::mounted_tape::Restore> {
    use super::mounted_tape::Restore;
    if plane_bytes > MAX_PROGRAM_BYTES
        || zstd::zstd_safe::get_frame_content_size(frame)
            .ok()
            .flatten()
            != Some(plane_bytes as u64)
    {
        return Err(Restore::Corrupted);
    }
    let mut planes = Vec::new();
    planes
        .try_reserve_exact(plane_bytes)
        .map_err(|_| Restore::Memory)?;
    // (The frame's checksum is verified as it is expanded.)
    let expanded = zstd::bulk::Decompressor::new()
        .and_then(|mut decoder| decoder.decompress_to_buffer(frame, &mut planes))
        .map_err(|_| Restore::Corrupted)?;
    if expanded != plane_bytes || planes.len() != plane_bytes {
        return Err(Restore::Corrupted);
    }
    let inputs32 = u32::try_from(inputs).map_err(|_| Restore::Corrupted)?;
    let ops =
        compact::unpack_stored(inputs32, constants, &planes).map_err(|_| Restore::Corrupted)?;
    drop(planes);
    if outputs
        .iter()
        .any(|slot| *slot as usize >= inputs + ops.len())
    {
        return Err(Restore::Corrupted);
    }
    Ok(Regs::of(inputs, &ops, outputs))
}

/// An instruction's public-program record: tag, then its two words.
pub(super) fn op_words(op: Op) -> [u32; 3] {
    match op {
        Op::Add(a, b) => [0, a, b],
        Op::Sub(a, b) => [1, a, b],
        Op::Mul(a, b) => [2, a, b],
        Op::Scale(a, b) => [3, a, b],
        Op::Const(a) => [4, a, 0],
    }
}

#[cfg(test)]
#[path = "compact_program_fixture_tests.rs"]
mod compact_fixture;

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_pasta::{Fp, Fq};

    fn sample<F: Scalar>(primary: bool) -> UniformCircuit<F> {
        let mut w = crate::full::Wiring::default();
        let f = w.family(0, 1);
        w.push(Array {
            name: "artifact relation",
            family: f,
            rho: 0,
            r_count: 1,
            fixed: false,
            lookups: vec![],
            widths: vec![255, 255],
            rows: vec![[own(0, 1), own(0, 1), own(1, 1)]],
            values: vec![vec![F::from(7)], vec![F::from(49)]],
        });
        for slot in if primary {
            vec![124, 125, 126, 127]
        } else {
            vec![124, 126]
        } {
            let a = w.push(Array {
                name: "artifact link slot",
                family: f,
                rho: 0,
                r_count: 1,
                fixed: false,
                lookups: vec![],
                widths: vec![255],
                rows: vec![],
                values: vec![vec![F::ZERO]],
            });
            w.io_arrays.push((a, slot));
            w.link.io.push((a, slot));
        }
        w.link.io_values = Some(Box::new(move |rho, r| {
            if primary {
                rho.chunks_exact(16)
                    .chain(r.chunks_exact(16))
                    .map(|b| F::from_u128(u128::from_le_bytes(b.try_into().unwrap())))
                    .collect()
            } else {
                [rho, r]
                    .into_iter()
                    .map(|b| {
                        F::from_u128(u128::from_le_bytes(b[..16].try_into().unwrap()))
                            + F::from_u128(u128::from_le_bytes(b[16..].try_into().unwrap()))
                                * F::from(2).pow_vartime([128])
                    })
                    .collect()
            }
        }));
        let (a, p, n, t, c) = w.finish();
        UniformCircuit::build_with_copies(
            if primary { "P-uniform" } else { "S-uniform" },
            a,
            p,
            n,
            t,
            c,
            10,
            64,
            b"public artifact fixture",
        )
        .0
    }
    fn check<F: Scalar>(primary: bool) {
        let c = sample::<F>(primary);
        let bytes = c.export_program().unwrap();
        let packed: PublicProgram = compact::decode(&bytes).unwrap();
        assert_eq!(packed.operations.len(), c.plan().regs.ops.len() * 9);
        assert_eq!(packed.constants.len(), c.plan().pool.len() * 32);
        assert_eq!(
            unpack_fixed_fields::<F>(&packed.fixed, c.fixed_values.len())
                .unwrap()
                .expanded(),
            c.fixed_values.expanded()
        );
        assert!(
            bytes.len()
                < packed.operations.len() + packed.constants.len() + packed.fixed.len() + 8192,
            "Norito raw byte blobs must not acquire per-byte/record framing"
        );
        let loaded = UniformCircuit::<F>::import_program(&bytes, primary).unwrap();
        assert_eq!(c.program_digest(), loaded.program_digest());
        assert_eq!(c.layout(), loaded.layout());
        assert!(loaded.arrays.is_empty());
        let mut rng = SpikeRng::new(b"artifact parity");
        for _ in 0..4 {
            let rx = (0..c.shape.sx).map(|_| rng.scalar()).collect::<Vec<_>>();
            let ry = (0..c.shape.sz()).map(|_| rng.scalar()).collect::<Vec<_>>();
            let ch = [rng.scalar(), rng.scalar()];
            assert_eq!(c.evals(&rx, &ry, &ch), loaded.evals(&rx, &ry, &ch));
        }
        let rho = [37; 32];
        let r = [19; 32];
        assert_eq!(c.link_io(&rho, &r), loaded.link_io(&rho, &r));
        assert!(UniformCircuit::<F>::import_program(&bytes, !primary).is_err());
        assert!(UniformCircuit::<F>::import_program(&bytes[..bytes.len() - 1], primary).is_err());
        let mut p: PublicProgram = compact::decode(&bytes).unwrap();
        p.operations = compact::pack(p.inputs, || std::iter::once(Op::Mul(u32::MAX, 0))).unwrap();
        assert!(
            UniformCircuit::<F>::import_program(&compact::encode(&p).unwrap(), primary).is_err()
        );
        let mut p: PublicProgram = compact::decode(&bytes).unwrap();
        p.geometry[5] = u32::MAX;
        p.geometry[6] = u32::MAX;
        assert!(
            UniformCircuit::<F>::import_program(&compact::encode(&p).unwrap(), primary).is_err()
        );
        for field in 0..3 {
            let mut p: PublicProgram = compact::decode(&bytes).unwrap();
            match field {
                0 => {
                    p.operations.push(0);
                }
                1 => {
                    p.constants.push(0);
                }
                _ => {
                    p.fixed.push(0);
                }
            }
            assert!(
                UniformCircuit::<F>::import_program(&compact::encode(&p).unwrap(), primary)
                    .is_err(),
                "partial fixed-width records are not canonical"
            );
        }
        let mut p: PublicProgram = compact::decode(&bytes).unwrap();
        p.constants.extend_from_slice(&[255; 32]);
        assert!(
            UniformCircuit::<F>::import_program(&compact::encode(&p).unwrap(), primary).is_err(),
            "each field must be strictly below its modulus"
        );
    }
    #[test]
    fn public_program_roundtrips_without_private_witnesses() {
        check::<Fp>(true);
        check::<Fq>(false);
    }

    /// An installed program's tape can leave memory and come back: the
    /// restored tape is the installed one word for word (the same digest,
    /// exported bytes and evaluations), however often and from however many
    /// threads it is dropped and used. A restore from damaged stored
    /// instructions is refused, whether the damage is caught by the frame's
    /// checksum or only by the digest of the installed instructions, the
    /// tape stays out, and the same installation restores again once its
    /// stored form is whole. A built circuit has no mounted tape.
    #[test]
    fn an_installed_tape_leaves_memory_and_returns_the_same_tape() {
        use crate::uniform::TapeRestore;
        fn words<F: Scalar>(c: &UniformCircuit<F>) -> Vec<(Op, Slot)> {
            c.plan().regs.ops.iter().collect()
        }
        fn check<F: Scalar>(primary: bool) {
            let built = sample::<F>(primary);
            built.unmount_program();
            assert!(built.mounted_program().is_none());
            assert_eq!(built.mount_program(), Ok(()));
            let bytes = built.export_program().unwrap();
            let mut loaded = UniformCircuit::<F>::import_program(&bytes, primary).unwrap();
            // Stored at installation, in memory, never restored.
            let (resident, stored, restored) = loaded.mounted_program().unwrap();
            assert!(resident && stored > 0 && restored == 0);
            let digest = loaded.program_digest();
            let installed = words(&loaded);
            assert!(!installed.is_empty());
            let mut rng = SpikeRng::new(b"mounted tape parity");
            let points: Vec<(Vec<F>, Vec<F>, [F; 2])> = (0..3)
                .map(|_| {
                    (
                        (0..loaded.shape.sx).map(|_| rng.scalar()).collect(),
                        (0..loaded.shape.sz()).map(|_| rng.scalar()).collect(),
                        [rng.scalar(), rng.scalar()],
                    )
                })
                .collect();
            let values = |c: &UniformCircuit<F>| -> Vec<(F, F, F)> {
                points
                    .iter()
                    .map(|(rx, ry, ch)| c.evals(rx, ry, ch))
                    .collect()
            };
            let expected = values(&loaded);
            assert_eq!(expected, values(&built));
            for round in 1..=3 {
                loaded.unmount_program();
                assert_eq!(loaded.mounted_program(), Some((false, stored, round - 1)));
                match round {
                    1 => assert_eq!(loaded.program_digest(), digest),
                    2 => assert_eq!(values(&loaded), expected),
                    _ => assert_eq!(loaded.mount_program(), Ok(())),
                }
                assert_eq!(loaded.mounted_program(), Some((true, stored, round)));
                assert!(words(&loaded) == installed);
                assert_eq!(loaded.export_program().unwrap(), bytes);
                assert_eq!(loaded.check_declared_degrees(), Ok(()));
            }
            // Unmounting frees the register instructions (eight bytes each)
            // and restoring allocates them again.
            let (_, _, freed) = crate::prof::counted::thread_peak(|| loaded.unmount_program());
            assert!(freed <= -(8 * installed.len() as i64), "{freed}");
            let (_, _, back) = crate::prof::counted::thread_peak(|| loaded.mount_program());
            assert!(back >= 8 * installed.len() as i64, "{back}");
            // A damaged frame (its checksum), a damaged digest (the
            // comparison with the installed instructions) and a wrong
            // length are each refused; nothing is restored, and undoing
            // the damage restores.
            for (round, what) in (0..3).enumerate() {
                let round = round + 1;
                loaded.unmount_program();
                assert!(loaded.damage_stored_program(what));
                assert_eq!(loaded.mount_program(), Err(TapeRestore::Corrupted));
                assert_eq!(loaded.mount_program(), Err(TapeRestore::Corrupted));
                assert_eq!(loaded.mounted_program(), Some((false, stored, 3 + round)));
                assert!(loaded.damage_stored_program(what));
                assert_eq!(loaded.mount_program(), Ok(()));
                assert!(words(&loaded) == installed);
                assert_eq!(loaded.program_digest(), digest);
            }
            // A restore refused for want of memory is reported as that.
            loaded.unmount_program();
            loaded.refuse_program_restores(1);
            assert_eq!(loaded.mount_program(), Err(TapeRestore::Memory));
            loaded.refuse_program_restores(0);
            assert_eq!(loaded.mount_program(), Ok(()));
            let restored = loaded.mounted_program().unwrap().2;
            assert_eq!(restored, 8);
            // Readers and droppers together: every evaluation is the
            // installed tape's.
            std::thread::scope(|scope| {
                for _ in 0..4 {
                    scope.spawn(|| {
                        for _ in 0..40 {
                            assert!(values(&loaded) == expected);
                        }
                    });
                }
                scope.spawn(|| {
                    for _ in 0..200 {
                        loaded.unmount_program();
                    }
                });
            });
            assert_eq!(loaded.program_digest(), digest);
        }
        check::<Fp>(true);
        check::<Fq>(false);
    }

    /// A refused restore reaches an evaluating caller as a stop with its
    /// reason, never as another program's values.
    #[test]
    #[should_panic(expected = "stored instructions are corrupted")]
    fn an_evaluation_never_runs_on_a_damaged_restore() {
        let built = sample::<Fp>(true);
        let bytes = built.export_program().unwrap();
        let mut loaded = UniformCircuit::<Fp>::import_program(&bytes, true).unwrap();
        loaded.unmount_program();
        assert!(loaded.damage_stored_program(1));
        let _ = loaded.program_digest();
    }

    /// Degrees come from the tape, never from the declaration: inputs r_x0,
    /// r_x1, r_y0, r_y1, alpha, beta (slots 0-5).
    #[test]
    fn matrix_tape_degrees_are_derived_not_declared() {
        let layout = (2, 2, 2);
        let mut ops = vec![
            Op::Mul(0, 2), // 6: r_x0 r_y0
            Op::Mul(6, 1), // 7: r_x0 r_x1 r_y0
            Op::Mul(5, 5), // 8: beta^2
            Op::Mul(7, 8), // 9: r_x0 r_x1 r_y0 beta^2
            Op::Sub(4, 3), // 10: alpha - r_y1
            Op::Mul(9, 10),
            Op::Const(0),     // 12
            Op::Scale(11, 0), // 13
            Op::Add(13, 12),  // 14
        ];
        let honest = [14, 7, 6];
        assert_eq!(check_tape_degrees(&ops, 6, layout, honest, (1, 2)), Ok(()));
        // An over-declaration is only conservative.
        assert_eq!(check_tape_degrees(&ops, 6, layout, honest, (1, 9)), Ok(()));
        let low_beta = check_tape_degrees(&ops, 6, layout, honest, (1, 1)).unwrap_err();
        assert!(low_beta.contains("degree 2 in beta"), "{low_beta}");
        let low_alpha = check_tape_degrees(&ops, 6, layout, honest, (0, 2)).unwrap_err();
        assert!(low_alpha.contains("degree 1 in alpha"), "{low_alpha}");
        // Not multilinear: r_x0 squared, then r_y1 squared, in some output.
        ops.push(Op::Mul(0, 6)); // 15
        let squared = check_tape_degrees(&ops, 6, layout, [14, 15, 6], (1, 2)).unwrap_err();
        assert!(
            squared.contains("output 1 has formal degree 2 in r_x[0]"),
            "{squared}"
        );
        ops.push(Op::Mul(10, 3)); // 16: (alpha - r_y1) r_y1
        let squared = check_tape_degrees(&ops, 6, layout, [14, 7, 16], (1, 2)).unwrap_err();
        assert!(squared.contains("degree 2 in r_y[1]"), "{squared}");
        // Repeated squaring saturates and stays refused at any declaration.
        let mut tower = vec![Op::Mul(5, 5)];
        for i in 0..9 {
            tower.push(Op::Mul(6 + i, 6 + i));
        }
        let top = 6 + tower.len() as u32 - 1;
        let saturated = check_tape_degrees(&tower, 6, layout, [top, 0, 0], (1, 128)).unwrap_err();
        assert!(saturated.contains("degree 255 in beta"), "{saturated}");
        // Layout, forward operands and outputs are part of the check.
        assert!(check_tape_degrees(&ops, 5, layout, honest, (1, 2)).is_err());
        assert!(check_tape_degrees(&[Op::Mul(6, 0)], 6, layout, [0, 0, 0], (1, 2)).is_err());
        assert!(check_tape_degrees(&ops, 6, layout, [99, 0, 0], (1, 2)).is_err());
    }

    #[test]
    fn register_degree_masks_match_byte_degrees_at_layout_boundaries() {
        for coordinates in [14, 16, 44, 63, 64] {
            for challenges in 0..=2 {
                let inputs = coordinates + challenges;
                let layout = (coordinates / 2, coordinates - coordinates / 2, challenges);
                let last_coord = coordinates as Slot - 1;
                let slot = inputs as Slot;
                let mut ops = vec![
                    Op::Mul(0, last_coord),          // Distinct coordinates.
                    Op::Mul(last_coord, last_coord), // Includes bit 62 in the widest mask.
                    Op::Const(0),                    // A clean value after a nonlinear one.
                    Op::Add(slot + 1, slot + 2),
                    Op::Scale(slot + 3, 0),
                    Op::Sub(slot, slot),
                    Op::Mul(slot + 5, last_coord),
                ];
                for ch in coordinates..inputs {
                    let mut power = ch as Slot;
                    for _ in 0..8 {
                        ops.push(Op::Mul(power, power));
                        power = slot + ops.len() as Slot - 1;
                    }
                    ops.push(Op::Mul(power, slot));
                }
                // Keeping each intermediate as an output in turn changes
                // last uses and exercises the compiler's aliased writes.
                for out in slot..slot + ops.len() as Slot {
                    let regs = Regs::of(inputs, &ops, [slot, out, slot + 2]);
                    for declared in [(0, 0), (1, 1), (1, 128), (128, 128)] {
                        let oracle = check_byte_degrees(
                            &regs,
                            layout.0,
                            layout.1,
                            declared,
                            regs.count * inputs,
                        );
                        if coordinates < 64 {
                            assert_eq!(
                                multilinear_degrees_fit(&regs, coordinates, declared),
                                oracle.is_ok()
                            );
                        }
                        assert_eq!(check_register_degrees(&regs, layout, declared), oracle);
                    }
                }
            }
        }
    }

    /// A canonical, in-bounds tape whose real degree exceeds its declaration
    /// is refused at import and by native admission's recheck.
    #[test]
    fn imported_tape_above_declared_degree_is_refused() {
        fn run<F: Scalar>(primary: bool) {
            let c = sample::<F>(primary);
            assert_eq!(c.check_declared_degrees(), Ok(()));
            let bytes = c.export_program().unwrap();
            let honest = UniformCircuit::<F>::import_program(&bytes, primary).unwrap();
            assert_eq!(honest.check_declared_degrees(), Ok(()));
            let mut p: PublicProgram = compact::decode(&bytes).unwrap();
            // Square r_x[0] and make it A's evaluation: still a valid
            // straight-line program, but no longer the matrices' MLE.
            let mut ops = compact::unpack(p.inputs, p.constants.len() / 32, &p.operations).unwrap();
            let slot = p.inputs + ops.len() as u32;
            ops.push(Op::Mul(0, 0));
            p.operations = compact::pack(p.inputs, || ops.iter().copied()).unwrap();
            p.outputs[0] = slot;
            let refused =
                UniformCircuit::<F>::import_program(&compact::encode(&p).unwrap(), primary)
                    .err()
                    .expect("a squared r_x tape must be refused");
            assert!(refused.contains("formal degree 2 in r_x[0]"), "{refused}");
        }
        run::<Fp>(true);
        run::<Fq>(false);
    }
    #[test]
    fn fixed_padding_runs_have_one_bounded_canonical_encoding() {
        for values in [
            vec![],
            vec![Fp::ZERO; 4096],
            vec![Fp::ONE; 4096],
            vec![Fp::ZERO, Fp::ONE, Fp::from(2), Fp::ZERO, Fp::ONE],
        ] {
            let encoded = pack_fixed_fields(&FixedValues::Dense(values.clone())).unwrap();
            assert_eq!(
                unpack_fixed_fields::<Fp>(&encoded, values.len())
                    .unwrap()
                    .expanded(),
                values
            );
            assert_eq!(
                pack_fixed_fields(&unpack_fixed_fields::<Fp>(&encoded, values.len()).unwrap())
                    .unwrap(),
                encoded
            );
        }
        assert_eq!(
            pack_fixed_fields(&FixedValues::Dense(vec![Fp::ZERO; 4096]))
                .unwrap()
                .len(),
            5
        );
        let zero = [0, 1, 0, 0, 0];
        for bad in [
            vec![0],
            vec![2, 1, 0, 0, 0],
            vec![0, 0, 0, 0, 0],
            vec![0, 3, 0, 0, 0],
            [zero, zero].concat(),
            [vec![1, 1, 0, 0, 0], vec![0; 32]].concat(),
            [vec![1, 1, 0, 0, 0], vec![255; 32]].concat(),
            vec![1, 1, 0, 0, 0, 1],
        ] {
            assert!(
                unpack_fixed_fields::<Fp>(&bad, 2).is_err(),
                "noncanonical runs: {bad:?}"
            );
        }
        assert!(unpack_fixed_fields::<Fp>(&zero, 0).is_err());
        assert!(unpack_fixed_fields::<Fp>(&[], MAX_PROGRAM_BYTES / 32 + 1).is_err());
    }

    /// The actual eight saved public programs of a complete chain run import
    /// with their tapes inside the declared degrees (formal propagation).
    #[test]
    #[ignore = "requires saved full-backend-chain public programs"]
    fn saved_programs_have_their_declared_matrix_degrees() {
        let directory = std::env::var_os("KAGEMUSHA_SPARTAN_PROGRAMS")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| {
                std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("output/full-backend-chain")
            });
        fn check<F: Scalar>(path: &std::path::Path, primary: bool) {
            let bytes = std::fs::read(path).unwrap();
            let loaded = UniformCircuit::<F>::import_program(&bytes, primary)
                .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            assert_eq!(loaded.check_declared_degrees(), Ok(()));
            let tape = loaded.plan();
            eprintln!(
                "{}: sx={} sz={} constraints={} challenges={} declared degrees={:?}, {} instructions, {} live registers: within declared degrees",
                path.file_name().unwrap().to_string_lossy(),
                loaded.shape.sx,
                loaded.shape.sz(),
                loaded.constraints,
                loaded.phase2_challenges(),
                loaded.challenge_degrees(),
                tape.regs.ops.len(),
                tape.registers(),
            );
        }
        for kind in 0..4 {
            check::<Fp>(
                &directory.join(format!("research-kind-{kind}-primary.norito")),
                true,
            );
            check::<Fq>(
                &directory.join(format!("research-kind-{kind}-secondary.norito")),
                false,
            );
        }
    }

    /// Read the actual eight-program closed profile. No compiler warm-up or
    /// private witness is needed, and the retained artifact bytes are never changed.
    #[test]
    #[ignore = "requires saved authenticated full-backend-chain public programs"]
    fn all_eight_saved_programs_preserve_bytes_digests_and_reduce_fixed_residency() {
        let directory = std::env::var_os("KAGEMUSHA_SPARTAN_DEVICE_ARTIFACTS")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| {
                std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("output/full-backend-chain/native-device")
            });
        let manifest_bytes = std::fs::read(directory.join("parameter-manifest.norito")).unwrap();
        assert_eq!(
            norito::core::from_bytes_view(&manifest_bytes)
                .unwrap()
                .flags(),
            norito::core::V1_LAYOUT_FLAGS
        );
        let manifest: crate::native::ParameterManifest = norito::decode_from_bytes_with_limits(
            &manifest_bytes,
            norito::canonical_decode_limits(manifest_bytes.len()),
        )
        .unwrap();
        {
            let _flags = norito::core::DecodeFlagsGuard::enter(norito::core::V1_LAYOUT_FLAGS);
            assert_eq!(norito::to_bytes(&manifest).unwrap(), manifest_bytes);
        }
        let root = directory.parent().unwrap();
        fn check<F: Scalar>(
            path: &std::path::Path,
            primary: bool,
            expected: [u8; 32],
        ) -> (u128, u128) {
            let bytes = std::fs::read(path).unwrap();
            let mut loaded = UniformCircuit::<F>::import_program(&bytes, primary).unwrap();
            assert_eq!(
                loaded.program_digest(),
                expected,
                "exact saved manifest program pin"
            );
            assert_eq!(
                loaded.export_program().unwrap(),
                bytes,
                "unchanged canonical wire bytes"
            );
            let heap = loaded.fixed_values.heap_bytes();
            let FixedValues::Runs {
                spans,
                literals,
                len,
            } = &loaded.fixed_values
            else {
                panic!("import must stay compact")
            };
            assert_eq!(
                heap,
                (spans.len() * std::mem::size_of::<fixed_values::LiteralSpan>()
                    + literals.len() * std::mem::size_of::<F>()) as u128
            );
            let expanded_bytes = (*len * std::mem::size_of::<F>()) as u128;
            eprintln!(
                "fixed tail {}: logical_fields={} literals={} spans={} retained_bytes={} expanded_bytes={}",
                path.file_name().unwrap().to_string_lossy(),
                len,
                literals.len(),
                spans.len(),
                heap,
                expanded_bytes
            );
            let compact_accounting = loaded.proving_memory_accounting().retained_bytes;
            // Keep the unchanged Circuit API honest and compare accounting with
            // precisely the same program in its former dense representation.
            let expanded = Circuit::fixed_values(&loaded, &loaded.shape);
            let dense_heap = (expanded.capacity() * std::mem::size_of::<F>()) as u128;
            loaded.fixed_values = FixedValues::Dense(expanded);
            assert_eq!(
                loaded.proving_memory_accounting().retained_bytes as u128 + heap,
                compact_accounting as u128 + dense_heap,
                "exact retained accounting delta"
            );
            assert_eq!(
                loaded.program_digest(),
                expected,
                "identical dense logical digest"
            );
            assert_eq!(
                loaded.export_program().unwrap(),
                bytes,
                "identical dense codec"
            );
            (heap, expanded_bytes)
        }
        let (mut heap, mut expanded) = (0, 0);
        for kind in 0..4 {
            for (h, e) in [
                check::<Fp>(
                    &root.join(format!("research-kind-{kind}-primary.norito")),
                    true,
                    manifest.primary[kind],
                ),
                check::<Fq>(
                    &root.join(format!("research-kind-{kind}-secondary.norito")),
                    false,
                    manifest.secondary[kind],
                ),
            ] {
                heap += h;
                expanded += e;
            }
        }
        eprintln!(
            "all eight fixed tails: retained={heap} expanded={expanded} saved={}",
            expanded - heap
        );
        assert!(
            heap < expanded / 10,
            "the actual closed profile must retain its measured sparse tails"
        );
    }
}
