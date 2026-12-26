import Iroha.Isi.SorafsMarket.Common

/-!
# SoraFS release-manifest and topology authority: closed instructions

Both handlers check the exact deployment-scoped permission and then refuse: no path admits state.
-/

namespace Iroha.Isi.SorafsMarket.Admission

/-- The action families of a signer-authority instruction. -/
inductive Action where
  | configure | enroll | revoke | reserve | complete | expire
  | check (operator : AccountId)
  deriving DecidableEq, Repr

/-- Canonical bounds of the instruction, evaluated before the permission check. -/
structure Release where
  deployment : Nat
  action : Action
  bounded : Bool

def releasePerm (d : Nat) : Action → Perm
  | .configure | .enroll | .revoke => ⟨"CanManageSorafsReleaseManifestCustody", [d]⟩
  | .reserve | .complete | .expire => ⟨"CanOperateSorafsReleaseManifest", [d]⟩
  | .check _ => ⟨"CanCheckSorafsReleaseManifest", [d]⟩

/-- The observer of a Check is never its operator, and the operator holds the operating grant. -/
def Release.authorized (x : Release) (w : World Unit) (a : AccountId) : Bool :=
  x.bounded && w.ledger.account a && w.authz.holds a (releasePerm x.deployment x.action) &&
  (match x.action with
   | .check o => a != o && w.ledger.account o &&
     w.authz.holds o ⟨"CanOperateSorafsReleaseManifest", [x.deployment]⟩
   | _ => true)

/-- `MutateSorafsReleaseManifestAuthority`: refused whether or not the grant is held. -/
def Release.exec (a : AccountId) (x : Release) : Prog Unit Unit := do
  let w ← view
  require (x.authorized w a) .closed
  fail .closed

theorem Release.refused (a x w) : (Release.exec a x).run w = .error .closed := by
  simp only [Release.exec, run_bind, run_view, run_require]
  by_cases h : x.authorized w a = true <;> simp [h]

theorem Release.within (a x) : (Release.exec a x).Within Effects.none := by
  unfold Release.exec; effects

def topologyPerm (d : Nat) : Action → Perm
  | .configure | .enroll | .revoke => ⟨"CanManageSorafsTopologyCustody", [d]⟩
  | .reserve | .complete | .expire => ⟨"CanOperateSorafsTopologyApproval", [d]⟩
  | .check _ => ⟨"CanCheckSorafsTopologyApproval", [d]⟩

structure Topology where
  deployment : Nat
  action : Action

def Topology.authorized (x : Topology) (w : World Unit) (a : AccountId) : Bool :=
  w.ledger.account a && w.authz.holds a (topologyPerm x.deployment x.action) &&
  (match x.action with
   | .check o => a != o && w.ledger.account o &&
     w.authz.holds o ⟨"CanOperateSorafsTopologyApproval", [x.deployment]⟩
   | _ => true)

/-- `MutateSorafsTopologyAuthority`: refused whether or not the grant is held. -/
def Topology.exec (a : AccountId) (x : Topology) : Prog Unit Unit := do
  let w ← view
  require (x.authorized w a) .closed
  fail .closed

theorem Topology.refused (a x w) : (Topology.exec a x).run w = .error .closed := by
  simp only [Topology.exec, run_bind, run_view, run_require]
  by_cases h : x.authorized w a = true <;> simp [h]

theorem Topology.within (a x) : (Topology.exec a x).Within Effects.none := by
  unfold Topology.exec; effects

isi "iroha.instruction.v1::sorafs::MutateSorafsReleaseManifestAuthority" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs_release_manifest_authority.rs::impl Execute for MutateSorafsReleaseManifestAuthority",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_release_manifest_authority.rs::fn authorized("]
  model := Release.exec
  refusal := [Release.refused]
  effects := [Release.within]

isi "iroha.instruction.v1::sorafs::MutateSorafsTopologyAuthority" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs_topology_authority.rs::impl Execute for MutateSorafsTopologyAuthority",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_topology_authority.rs::pub(crate) fn authorized("]
  model := Topology.exec
  refusal := [Topology.refused]
  effects := [Topology.within]

end Iroha.Isi.SorafsMarket.Admission
