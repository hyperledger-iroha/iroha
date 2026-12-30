import ParliamentUpgrade.Enactment
import Iroha.Isi.Runtime.ParliamentBootstrap
import Iroha.Isi.Governance.AnonRuntime

/-! The proposer and the G3 execution gate read the same retained Taira bootstrap certificate. -/

-- Rust: crates/iroha_core/src/runtime/taira_parliament_bootstrap.rs::pub(crate) fn certified_runtime_proposer(
-- Rust: crates/iroha_core/src/runtime/taira_parliament_bootstrap.rs::pub(crate) fn purpose_authority(
-- Rust: crates/iroha_core/src/runtime/taira_parliament_bootstrap.rs::fn scoped_plan(
-- Rust: crates/iroha_core/src/runtime/taira_parliament_bootstrap.rs::fn activated(
-- Rust: crates/iroha_core/src/runtime/taira_parliament_bootstrap.rs::fn plan_record_matches(
-- Rust: crates/iroha_core/src/smartcontracts/isi/parliament_anonymous/runtime_upgrade.rs::impl Execute for CreateAnonymousRuntimeUpgradeAttemptV1
-- Rust: crates/iroha_core/src/governance/parliament_anonymous/world_pass/runtime_upgrade.rs::fn with_prepared<

namespace ParliamentUpgrade.BootstrapAuthority

open Iroha.Isi.Runtime.ChangeSets
open Iroha.Isi.Governance.Anonymous

/-- Only the operator named by an activated plan can create an attempt without an explicit grant. -/
theorem proposer_requires_activated_plan {env account tag small input world after c s}
    (run : (CreateRuntimeUpgradeAttempt.exec env account tag small input).run world = .ok ((), after))
    (noGrant : world.authz.holds account CreateRuntimeUpgradeAttempt.canPropose = false)
    (source : world.fam.bootstrapProposer = (activeBootstrap c s).map Certificate.runtimeProposer) :
    ∃ cert r, s.receipts .parliamentBootstrap = some cert ∧ cert.runtimeProposer = account ∧
      s.records cert.changeSet.id = some r ∧ r.changeSet = cert.changeSet ∧ r.notice = cert.notice ∧ r.window = 1 ∧
      r.status = .activated cert.changeSet.effective ∧ cert.changeSet.effective ≤ s.height := by
  have auth := (CreateRuntimeUpgradeAttempt.authority run).1
  simp only [noGrant, Bool.false_eq_true, false_or, source] at auth
  obtain ⟨cert, found, named⟩ := Option.map_eq_some_iff.mp auth
  obtain ⟨retained, _, _, _, _, _, height, r, row, change, notice, width, status⟩ := active_bootstrap_iff.mp found
  exact ⟨cert, r, retained, named, row, change, notice, width, status, height⟩

/-- On this projection a bootstrap purpose is authorized only for the same plan as the
authenticated, finalized schedule. A plan which was merely scheduled cannot supply it. -/
theorem execution_requires_activated_plan {context : Enactment.Context} {c s auth plan}
    (source : context.activeBootstrap = (activeBootstrap c s).map Certificate.plan)
    (ok : Enactment.authorized context (.bootstrap auth plan) = true) :
    auth = context.ownerAuthorization ∧ plan ≠ 0 ∧ ∃ cert r,
      s.receipts .parliamentBootstrap = some cert ∧ cert.plan = plan ∧
      s.records cert.changeSet.id = some r ∧ r.status = .activated cert.changeSet.effective ∧
      r.changeSet = cert.changeSet ∧ r.notice = cert.notice ∧ r.window = 1 ∧ cert.changeSet.effective ≤ s.height := by
  simp only [Enactment.authorized, Bool.and_eq_true, beq_iff_eq, bne_iff_ne, source] at ok
  obtain ⟨cert, found, named⟩ := Option.map_eq_some_iff.mp ok.2
  obtain ⟨retained, _, _, _, _, _, height, r, row, change, notice, width, status⟩ := active_bootstrap_iff.mp found
  exact ⟨ok.1.1, ok.1.2, cert, r, retained, named, row, status, change, notice, width, height⟩

end ParliamentUpgrade.BootstrapAuthority
