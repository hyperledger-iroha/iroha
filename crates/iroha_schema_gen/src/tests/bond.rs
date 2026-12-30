//! The native bond kernel exports its instruction family, record and events.

use super::{IntoSchema, assert_exported};
use iroha_data_model::{
    bond::{BondCashflowState, BondRecord, BondTerms},
    events::data::bond::BondEvent,
    isi::bond::{BondInstructionBox, RegisterBond},
    query::bond::FindBondById,
};

#[test]
fn bond_export_contains_instructions_record_events_and_singular_query() {
    let mut expected = BondInstructionBox::schema();
    BondRecord::update_schema_map(&mut expected);
    BondEvent::update_schema_map(&mut expected);
    // Iterable queries travel as erased payloads; the singular query is a schema type.
    FindBondById::update_schema_map(&mut expected);
    assert_exported(&expected);
    assert!(expected.contains_key::<RegisterBond>());
    assert!(expected.contains_key::<BondTerms>());
    assert!(expected.contains_key::<BondCashflowState>());
}
