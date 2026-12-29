use crate::common;
use common::assemble_words;
use ivm::{IVM, encoding, instruction};

const HALT_WORD: u32 = encoding::wide::encode_halt();

#[test]
fn branch_prediction_accuracy_loop() {
    let mut vm = IVM::new(u64::MAX);
    vm.set_register(1, 0);
    vm.set_register(2, 5);
    let prog = assemble_words(&[
        encoding::wide::encode_ri(instruction::wide::arithmetic::ADDI, 1, 1, 1),
        encoding::wide::encode_branch(instruction::wide::control::BLT, 1, 2, -1),
        HALT_WORD,
    ]);
    vm.load_program(&prog).unwrap();
    vm.run().unwrap();
    assert!(vm.branch_prediction_accuracy() > 0.5);
}
