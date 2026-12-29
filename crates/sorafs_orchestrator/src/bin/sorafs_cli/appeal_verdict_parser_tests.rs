// Exact appeal-verdict CLI parser regressions.
//
// Included by the binary's unit-test module so private parser behavior remains covered.

sorafs_orchestrator_cli_logical_case!(#[test] sync sorafs_orchestrator_cli_case_0076, "appeal_cli_verdict_parser_requires_exact_v1_spelling", "sorafs_cli/appeal_verdict_parser_tests.rs", 1, "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f35e0d562982a3b828e30bc3deee3bafb7a6204576848d765515d3f5eaf80bf2", "9d5312043e29a3319de6b608b690a40fe2ceddfe02f5ef67aff13e28e571ad49", "b50ea139dc41b3e39e35943d34c23122610f7cc792415a8c44b54c76d7c5c61f", 2 => { assert_eq!( parse_appeal_verdict("withdrawn_after_panel").unwrap(), AppealVerdict::WithdrawnAfterPanel ); for alias in [ "withdrawn-after-panel", "withdrawn_post", "pending", "ESCALATED", " escalated", ] { assert!( parse_appeal_verdict(alias).is_err(), "noncanonical CLI verdict {alias:?} must be rejected" ); } });
