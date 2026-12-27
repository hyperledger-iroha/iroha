//! Identifier helpers must select a single field.
use iroha_data_model_derive::IdEqOrdHash;

#[derive(IdEqOrdHash)]
#[id]
struct Misplaced {
    id: u64,
}

#[derive(IdEqOrdHash)]
struct Ambiguous {
    #[id]
    first: u64,
    #[id(transparent)]
    second: u64,
}

#[derive(IdEqOrdHash)]
struct AmbiguousTuple(#[id(transparent)] u64, #[id] u32);

fn main() {}
