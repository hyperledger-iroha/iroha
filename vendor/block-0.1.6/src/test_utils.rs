//! Exercise the native Blocks runtime with the published crate's test cases.
use {Block, ConcreteBlock, RcBlock};

pub fn get_int_block_with(i: i32) -> RcBlock<(), i32> {
    ConcreteBlock::new(move || i).copy()
}

pub fn get_add_block_with(i: i32) -> RcBlock<(i32,), i32> {
    ConcreteBlock::new(move |a| a + i).copy()
}

pub fn invoke_int_block(block: &Block<(), i32>) -> i32 {
    unsafe { block.call(()) }
}

pub fn invoke_add_block(block: &Block<(i32,), i32>, a: i32) -> i32 {
    unsafe { block.call((a,)) }
}
