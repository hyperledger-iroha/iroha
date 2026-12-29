//! Independent normalization, private transition and framing checks.

use super::*;
use iroha_crypto::{
    HiddenRamFheInstruction as Op, RamLfeAssociatedDataHashV1, RamLfeExecutionContextIdV1,
    RamLfeFunctionIdentityV1, RamLfeQueryLimitV1,
};

const KEY_BYTES: [u8; 32] = [0x23; 32];
const MASK: [u8; 32] = [0x71; 32];

fn program(count: usize) -> HiddenRamFheProgram {
    let mut builder = HiddenRamFheProgram::builder().unwrap();
    let instructions = [
        Op::LoadState(1, 31),
        Op::LoadInput(2, 63),
        Op::Add(1, 1, 2),
        Op::StoreState(28, 1),
        Op::LoadState(1, 28),
        Op::LoadConst(3, 256),
        Op::MulPlain(1, 1, 256),
        Op::SubPlain(1, 1, 0),
        Op::AddPlain(1, 1, 256),
        Op::SubPlain(3, 3, 256),
        Op::Add(1, 3, 1),
        Op::Output(1),
    ];
    for i in 0..count - 1 {
        builder.push(instructions[i % instructions.len()]).unwrap();
    }
    builder.push(Op::Output(1)).unwrap();
    builder.finish().unwrap()
}

fn sample(count: usize, column: u8) -> (Projection, Public, HiddenRamFheProgram) {
    let program = program(count);
    let key = RamLfeProgramKeyV1::from_bytes(KEY_BYTES).unwrap();
    let function = RamLfeFunctionIdentityV1::commit(
        RamLfeClassV1::Affine,
        &key,
        &program,
        RamLfeQueryLimitV1::new(1, 1).unwrap(),
    )
    .unwrap();
    let id = function.id().unwrap();
    let ad = RamLfeAssociatedDataHashV1::commit(b"projection test").unwrap();
    let context = RamLfeExecutionContextIdV1::commit(b"test context").unwrap();
    let initial = RamLfeInitialMemoryV1::derive(&key, id, ad).unwrap();
    let memory =
        RamLfeInitializedMemoryCommitmentV1::commit(&key, id, ad, context, &initial).unwrap();
    let coefficients = project(&program, column, &initial).unwrap();
    let profile = BgvProfile::new(
        iroha_fhe::bgv::BgvCandidate::AffineF257
            .review_parameters()
            .unwrap(),
    )
    .unwrap();
    let output = commitment(&pack_column(&profile, &MASK, &coefficients).unwrap());
    let relation = Projection {
        column,
        tape: Tape::get().unwrap(),
        initializer: Layout::new(Frame::Initializer(function.function), &[32]).unwrap(),
        state: Layout::new(Frame::State(id, ad), &[32]).unwrap(),
        blinding: Layout::new(Frame::Blinding(id, ad, context), &[32]).unwrap(),
        memory: Layout::new(Frame::Memory(id, ad), &[48, 64]).unwrap(),
    };
    let public = Public {
        receipt: [0x35; 48],
        function: *function.function.as_bytes(),
        initializer: *function.initializer.as_bytes(),
        memory: *memory.as_bytes(),
        output,
        role: [column; 48],
    };
    (relation, public, program)
}

#[test]
fn affine_projections_match_native_commitments_and_normalizer() {
    assert!(Frame::Function(0).probe(0).is_err());
    assert!(Frame::Function(257).probe(0).is_err());
    let mut shape = None;
    for (count, column) in [(1, 0), (2, 1), (3, 0), (13, 0), (255, 64), (256, 0)] {
        let (relation, public, program) = sample(count, column);
        let dimensions = (relation.witness_bits(), relation.constraints());
        assert_eq!(*shape.get_or_insert(dimensions), dimensions);
        assert_eq!(dimensions, (PROJECTION_WITNESS_BITS, PROJECTION_EMITTED));
        assert_eq!(
            10_938 + 22 * (relation.witness_bits() / 8),
            PROJECTION_PROOF_BYTES
        );
        relation
            .trace(&public, &KEY_BYTES, &MASK, &program)
            .unwrap();
    }
}

#[test]
fn private_tape_memory_transition_and_output_mutations_are_rejected() {
    let (relation, public, program) = sample(256, 64);
    let mut trace = circuit::Trace::empty(0);
    trace.bytes = relation
        .trace(&public, &KEY_BYTES, &MASK, &program)
        .unwrap();
    relation.emit(&public, &mut trace);
    assert!(!trace.invalid);
    assert_eq!(trace.constraints, relation.constraints());
    for bit in [
        KEY,
        BLIND,
        TAPE,
        TAPE + 1,
        TAPE + 5,
        TAPE + 12,
        TAPE + 20,
        AUX - 1,
        AUX,
        AUX + 512 + initializer_bits(&relation) + 128,
        relation.witness_bits() - 1,
    ] {
        trace.bytes[bit / 8] ^= 1 << (bit % 8);
        trace.invalid = false;
        relation.emit(&public, &mut trace);
        assert!(trace.invalid, "changed private bit {bit}");
        trace.bytes[bit / 8] ^= 1 << (bit % 8);
    }
}

fn initializer_bits(relation: &Projection) -> usize {
    (relation.initializer.frame_bits() / (8 * circuit::RATE) + 1) * 12 * 1600
}

#[test]
fn all_columns_reconstruct_the_maximum_tape_and_all_outputs() {
    use iroha_crypto::{RamLfeReferenceInputV1, ram_lfe_reference_execute_v1};
    // 64 input-dependent updates and 64 ordered writes fill all 256 rows.
    let mut builder = HiddenRamFheProgram::builder().unwrap();
    for i in 0..64 {
        for instruction in [
            Op::LoadInput(1, i),
            Op::MulPlain(1, 1, u64::from(256 - i)),
            Op::Add(0, 0, 1),
            Op::Output(0),
        ] {
            builder.push(instruction).unwrap();
        }
    }
    let program = builder.finish().unwrap();
    let memory = RamLfeInitialMemoryV1::from_lanes(&[256; 32]).unwrap();
    let lanes = (0..32 * 9).map(|i| i % 9 == 8).collect::<Vec<_>>();
    let input = RamLfeReferenceInputV1::from_bytes(&std::array::from_fn::<_, 63, _>(|i| {
        (i * 13 + 255) as u8
    }))
    .unwrap();
    let reference =
        ram_lfe_reference_execute_v1(RamLfeClassV1::Affine, &program, &memory, &input).unwrap();
    let mut trace = circuit::Trace::empty(AUX / 8);
    write_tape(&mut trace, &program);
    let mut assembled = [0u32; 64];
    for column in 0..=64 {
        let run = machine::execute(&mut trace, &mut |_, v| v, &lanes, column);
        assert!(!trace.invalid);
        let expected = project(&program, column, &memory).unwrap();
        let weight = if column == 0 {
            1
        } else {
            input.slots()[usize::from(column) - 1]
        };
        for (row, bits) in run.output.chunks_exact(16).enumerate() {
            let value = bits
                .iter()
                .rev()
                .fold(0u16, |a, &bit| (a << 1) | u16::from(bit));
            assert_eq!(value, expected.scalars()[row], "column {column}, row {row}");
            assembled[row] += u32::from(value) * u32::from(weight);
        }
    }
    assert_eq!(
        assembled.map(|v| (v % 257) as u16),
        reference.output().scalars()
    );
}
