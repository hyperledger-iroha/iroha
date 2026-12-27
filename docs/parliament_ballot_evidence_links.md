# Parliament ballot evidence links

Nine archived records still use paths from the directories where they were
written. This index maps 28 of those links to retained files and documents
[one missing receipt](#missing-original). The records and manifests remain
unchanged.

The retained files match their packages’ SHA-256 manifests. For the family
audit, the [source digests](validation/parliament_ballot_family_domains/audit/source-pins.json)
identify the exact Rust and specification snapshots. The
[oracle log receipt](validation/parliament_ballot_oracle_log_circuit/receipt.json)
names the same sampler accounting digest. Its helper and tests appear under
both their original and archived names in the
[oracle log manifest](validation/parliament_ballot_oracle_log_circuit/SHA256SUMS).

| Record | Original link | Retained file |
| --- | --- | --- |
| [Component families](validation/parliament_ballot_component_families/record/README.md) | `../parliament-family-domain-stage/README.md` | [Domain audit](validation/parliament_ballot_family_domains/audit/README.md) |
| [Component families](validation/parliament_ballot_component_families/record/README.md) | `arithmetic.py` | [arithmetic.py.template](validation/parliament_ballot_component_families/record/arithmetic.py.template) |
| [Component families](validation/parliament_ballot_component_families/record/README.md) | `capture.py` | [capture.py.template](validation/parliament_ballot_component_families/record/capture.py.template) |
| [Content lifetime](validation/parliament_ballot_content_lifetime/review/README.md) | `../parliament-family-domain-stage/README.md` | [Domain audit](validation/parliament_ballot_family_domains/audit/README.md) |
| [Content lifetime](validation/parliament_ballot_content_lifetime/review/README.md) | `capture/receipt.json` | [receipt.json](validation/parliament_ballot_content_lifetime/capture/receipt.json) |
| [Content lifetime](validation/parliament_ballot_content_lifetime/review/README.md) | `capture/SHA256SUMS` | [SHA256SUMS](validation/parliament_ballot_content_lifetime/capture/SHA256SUMS) |
| [Content lifetime](validation/parliament_ballot_content_lifetime/review/README.md) | `test_independent_content_ledger.py` | [test_independent_content_ledger.py.template](validation/parliament_ballot_content_lifetime/source/target/parliament-ledger-content-extension-review/test_independent_content_ledger.py.template) |
| [Worker candidate](validation/parliament_ballot_current_candidate/README.md) | `build/build-receipt.json` | [Missing original](#missing-original) |
| [Family domains](validation/parliament_ballot_family_domains/audit/README.md) | `../../crates/iroha_parliament_ballot_proof/src/framing.rs` | [framing.rs.template](validation/parliament_ballot_family_domains/source/crates/iroha_parliament_ballot_proof/src/framing.rs.template) |
| [Family domains](validation/parliament_ballot_family_domains/audit/README.md) | `../../crates/iroha_parliament_ballot_proof/src/credential.rs` | [credential.rs.template](validation/parliament_ballot_family_domains/source/crates/iroha_parliament_ballot_proof/src/credential.rs.template) |
| [Family domains](validation/parliament_ballot_family_domains/audit/README.md) | `../../crates/iroha_parliament_ballot_proof/src/registration.rs` | [registration.rs.template](validation/parliament_ballot_family_domains/source/crates/iroha_parliament_ballot_proof/src/registration.rs.template) |
| [Family domains](validation/parliament_ballot_family_domains/audit/README.md) | `../../crates/iroha_parliament_ballot_proof/src/vote.rs` | [vote.rs.template](validation/parliament_ballot_family_domains/source/crates/iroha_parliament_ballot_proof/src/vote.rs.template) |
| [Family domains](validation/parliament_ballot_family_domains/audit/README.md) | `../../crates/iroha_parliament_ballot_proof/src/sealed_list.rs` | [sealed_list.rs.template](validation/parliament_ballot_family_domains/source/crates/iroha_parliament_ballot_proof/src/sealed_list.rs.template) |
| [Family domains](validation/parliament_ballot_family_domains/audit/README.md) | `../../crates/iroha_parliament_ballot_proof/src/test_codec.rs` | [test_codec.rs.template](validation/parliament_ballot_family_domains/source/crates/iroha_parliament_ballot_proof/src/test_codec.rs.template) |
| [Family domains](validation/parliament_ballot_family_domains/audit/README.md) | `../../specs/parliament_ballot_proof_arguments.md` | [parliament_ballot_proof_arguments.md.template](validation/parliament_ballot_family_domains/source/specs/parliament_ballot_proof_arguments.md.template) |
| [Family domains](validation/parliament_ballot_family_domains/audit/README.md) | `../../specs/parliament_private_ballot_design.md` | [parliament_private_ballot_design.md.template](validation/parliament_ballot_family_domains/source/specs/parliament_private_ballot_design.md.template) |
| [Family domains](validation/parliament_ballot_family_domains/audit/README.md) | `../../specs/parliament_ballot_b6_hidden_assignment_deletion.md` | [parliament_ballot_b6_hidden_assignment_deletion.md.template](validation/parliament_ballot_family_domains/source/specs/parliament_ballot_b6_hidden_assignment_deletion.md.template) |
| [Family domains](validation/parliament_ballot_family_domains/audit/README.md) | `../../specs/parliament_ballot_b6_hybrid_driver.md` | [parliament_ballot_b6_hybrid_driver.md.template](validation/parliament_ballot_family_domains/source/specs/parliament_ballot_b6_hybrid_driver.md.template) |
| [Family domains](validation/parliament_ballot_family_domains/audit/README.md) | `../../specs/parliament_ballot_b6_ideal_sampler_accounting.md` | [parliament_ballot_b6_ideal_sampler_accounting.md.template](validation/parliament_ballot_family_domains/source/specs/parliament_ballot_b6_ideal_sampler_accounting.md.template) |
| [Oracle log](validation/parliament_ballot_oracle_log_circuit/sources/spec.md) | `parliament_ballot_b6_ideal_sampler_accounting.md` | [Sampler accounting](validation/parliament_ballot_family_domains/source/specs/parliament_ballot_b6_ideal_sampler_accounting.md.template) |
| [Oracle log](validation/parliament_ballot_oracle_log_circuit/sources/spec.md) | `../scripts/parliament_ballot_oracle_log_circuit.py` | [helper.py](validation/parliament_ballot_oracle_log_circuit/sources/helper.py) |
| [Oracle log](validation/parliament_ballot_oracle_log_circuit/sources/spec.md) | `../scripts/tests/parliament_ballot_oracle_log_circuit_test.py` | [tests.py](validation/parliament_ballot_oracle_log_circuit/sources/tests.py) |
| [Oracle log](validation/parliament_ballot_oracle_log_circuit/sources/spec.md) | `../docs/validation/parliament_ballot_oracle_log_circuit/receipt.json` | [receipt.json](validation/parliament_ballot_oracle_log_circuit/receipt.json) |
| [Request families](validation/parliament_ballot_request_families/review/README.md) | `../parliament-request-family-envelope-stage/envelope.py` | [envelope.py.template](validation/parliament_ballot_request_families/record/envelope.py.template) |
| [Request families](validation/parliament_ballot_request_families/review/README.md) | `test_review.py` | [test_review.py.template](validation/parliament_ballot_request_families/review/test_review.py.template) |
| [Request families](validation/parliament_ballot_request_families/review/README.md) | `capture.py` | [capture.py.template](validation/parliament_ballot_request_families/review/capture.py.template) |
| [Request domains](validation/parliament_ballot_request_machine/reviews/domains/construction-review.md) | `review_domains.py` | [review_domains.py.template](validation/parliament_ballot_request_machine/reviews/domains/review_domains.py.template) |
| [L0 review](validation/parliament_ballot_request_machine/reviews/l0/construction-review.md) | `run_review.py` | [run_review.py.template](validation/parliament_ballot_request_machine/reviews/l0/run_review.py.template) |
| [Validated requests](validation/parliament_ballot_request_machine/reviews/validated/construction-review.md) | `test_independent_validated.py` | [test_independent_validated.py.template](validation/parliament_ballot_request_machine/reviews/validated/test_independent_validated.py.template) |

## Missing original

The [worker manifest](validation/parliament_ballot_current_candidate/SHA256SUMS)
and [B6 resource inventory](validation/parliament_ballot_b6/current-resource-coherence.json)
record SHA-256 `902f46bd42f203daa20d7d75b391cae76ec1beaebd3d692a4c8c55cef6f6d3eb`
for the earlier `build/build-receipt.json`. The file is absent from this
checkout. No commit in the available Git history tracks that path, including
`d4a45e6faed2`, which recorded the manifest.

The [reconciliation summary](validation/parliament_ballot_current_candidate/summary.json)
lists two changed inputs under `earlier_build_current_drift`. The
[later receipt](validation/parliament_ballot_current_candidate/build-v2/build-receipt.json)
has a different digest and cannot substitute for the earlier receipt.
