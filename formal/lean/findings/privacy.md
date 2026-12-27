# Privacy instruction findings

The Lean statements below establish properties of the instruction models. Source locations identify the corresponding Rust guards.

## Active X.509 records can exhaust their revocation capacity

Consider a valid X.509 trust anchor with 64 retained revisions, the latest active, with no active child policies. Even with governance authority, sufficient budget and the correct predecessor, revocation fails the lineage capacity check. The same holds for a certificate policy with 64 retained revisions. The two model theorems named `revocation_at_capacity_counterexample` quantify over every proposed terminal record. Both handlers also check their registry-wide revision cap before appending the terminal record. The first-release presentation verifier is closed, but governance can write these records. [Trust anchor theorem](../Iroha/Isi/Privacy/X509TrustAnchor.lean) · [Certificate policy theorem](../Iroha/Isi/Privacy/X509CertificatePolicy.lean) · [Trust anchor guard, privacy.rs line 2420](../../../crates/iroha_core/src/smartcontracts/isi/privacy.rs#L2420) · [Certificate policy guard, privacy.rs line 2693](../../../crates/iroha_core/src/smartcontracts/isi/privacy.rs#L2693)

Reserve space for one terminal transition per active lineage at both the lineage and registry levels, or store authenticated terminal status separately. Exercise revocation at both limits.

## An active confidential parameter record can have an empty effective interval

**Admission checked** on 2026-12-02 by `isi_findings::active_confidential_parameter_with_empty_interval_is_refused_by_initial_executor` in the shared checkout at `46bf38daa8`. The ordinary Initial executor refused both publication instructions for a manager with the parameter capability. Both parameter tables remained empty.

An authorized manager can publish a new Pedersen or Poseidon record with active status and activation and withdrawal both at height 5. It is present in the registry but unusable at every height. The effective interval includes the activation height and excludes the withdrawal height. If every active record must have a usable height, require withdrawal to be strictly greater than activation whenever both are present, at publication and lifecycle update. [Counterexample theorem](../Iroha/Isi/Privacy/WorldParams.lean) · [Pedersen publication, world.rs line 11917](../../../crates/iroha_core/src/smartcontracts/isi/world.rs#L11917) · [Poseidon publication, world.rs line 11970](../../../crates/iroha_core/src/smartcontracts/isi/world.rs#L11970) · [Effective-height predicate, confidential.rs line 1128](../../../crates/iroha_data_model/src/confidential.rs#L1128)

## Generic proof verification does not consult the registered proof-size limit

For an existing referenced key, changing only its `max_proof_bytes` leaves every modelled generic verification guard identical. For example, reducing the key limit below the length of an otherwise admissible attachment leaves the verdict and quota checks unchanged. Other transaction, block and backend limits still apply. The model theorem is an independence result and assumes no ability to construct a valid native proof. Enforce the referenced key's positive byte cap before backend verification, with the existing zero-limit semantics. [Independence theorem](../Iroha/Isi/Privacy/WorldProofVerify.lean) · [Generic handler, world.rs line 12335](../../../crates/iroha_core/src/smartcontracts/isi/world.rs#L12335) · [Registry lookup, world.rs line 12673](../../../crates/iroha_core/src/smartcontracts/isi/world.rs#L12673) · [Existing limit helper, world.rs line 1755](../../../crates/iroha_core/src/smartcontracts/isi/world.rs#L1755)
