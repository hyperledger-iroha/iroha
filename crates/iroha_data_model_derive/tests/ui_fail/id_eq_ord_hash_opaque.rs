//! An unrelated helper must not be registered by the identifier derive.
use iroha_data_model_derive::IdEqOrdHash;

trait Identifiable {
    type Id;
    fn id(&self) -> &Self::Id;
}

#[derive(IdEqOrdHash)]
#[opaque]
struct UnusedHelper {
    id: u64,
}

fn main() {}
