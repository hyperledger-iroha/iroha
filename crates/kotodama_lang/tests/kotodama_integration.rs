//! Consolidated integration-test harness for Kotodama language coverage.
#[path = "../../iroha_data_model/tests/fixtures/abi_v1_hash.rs"]
mod abi_v1_fixture;
#[path = "baseline_v1_corpus.rs"]
mod baseline_v1_corpus;
#[path = "branded_declarations.rs"]
mod branded_declarations;
#[path = "compile_fail_goldens.rs"]
mod compile_fail_goldens;
#[path = "cst_lossless.rs"]
mod cst_lossless;
#[path = "cst_structure.rs"]
mod cst_structure;
#[path = "documentation_fences.rs"]
mod documentation_fences;
#[path = "frontend_budgets.rs"]
mod frontend_budgets;
#[path = "multifile_syntax.rs"]
mod multifile_syntax;
#[path = "parser_recovery.rs"]
mod parser_recovery;
#[path = "secret_security_diagnostics.rs"]
mod secret_security_diagnostics;
#[path = "simple_contracts.rs"]
mod simple_contracts;
#[path = "sugar_zero_cost.rs"]
mod sugar_zero_cost;
#[path = "v1_contract_edges.rs"]
mod v1_contract_edges;
#[path = "v1_value_redesign.rs"]
mod v1_value_redesign;
