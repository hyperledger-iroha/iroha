import Iroha.Isi.SorafsMarket.Common

/-!
# Provider governance proposals

`ProposeSorafsProviderGovernance` retains one certificate-only Parliament record per action. The
record identifier is the fingerprint of the action and nothing else.
-/

namespace Iroha.Isi.SorafsMarket.Admission

/-- `SorafsProviderGovernanceActionV1`; admission material is opaque bytes. -/
inductive Gov where
  | admission (subject : Nat) (material : Nat)
  | establish (provider : Nat) (owner : AccountId)
  | rebind (provider : Nat) (expected next : AccountId)
  | remove (provider : Nat) (expected : AccountId)
  deriving DecidableEq, Repr

/-- `SorafsProviderGovernanceActionV1::validate`. -/
def Gov.valid (subjectOk : Nat → Nat → Bool) : Gov → Bool
  | .admission p m => subjectOk p m
  | .establish p _ => p != 0
  | .rebind p e n => e != n && p != 0
  | .remove p _ => p != 0

inductive PStatus where | proposed | rejected | approved | enacted | superseded
  deriving DecidableEq, Repr

/-- A retained proposal of any kind; `other` is a record of a different proposal family. -/
inductive PKind where
  | provider (g : Gov)
  | other (n : Nat)
  deriving DecidableEq, Repr

structure Proposal where
  proposer : AccountId
  kind : PKind
  height : Nat
  status : PStatus
  deriving DecidableEq, Repr

structure Proposals where
  subjectOk : Nat → Nat → Bool
  /-- `ProposalKind::fingerprint`. -/
  fingerprint : PKind → Nat
  /-- `GovernanceProposalRecord::first_release_exact_json_u64_invariant_error` finds nothing. -/
  exactU64 : Proposal → Bool
  /-- Standalone referendum, lock or tally state exists for the identifier. -/
  standalone : Nat → Bool
  /-- Bonded amount of every citizen. -/
  citizens : Table AccountId Nat
  bond : Nat
  proposals : Table Nat Proposal

/-- `ensure_certificate_only_proposal_v1`. -/
def Proposals.canonical (s : Proposals) (id : Nat) (p : Proposal) : Bool :=
  s.fingerprint p.kind == id && p.status == .proposed && s.exactU64 p && !s.standalone id

/-- The proposer is a bonded citizen. -/
def Proposals.citizen (s : Proposals) (a : AccountId) : Bool :=
  (s.citizens.get a).any (fun n => decide (s.bond ≤ n))

def Propose.record (b : Block) (a : AccountId) (g : Gov) : Proposal :=
  ⟨a, .provider g, b.height, .proposed⟩

/-- The table after a proposal: unchanged for an identical one that is still open. -/
def Propose.next (b : Block) (a : AccountId) (g : Gov) (s : Proposals) : Option Proposals :=
  match s.proposals.get (s.fingerprint (.provider g)) with
  | some p => do
    chk (p.kind == .provider g)
    chk (s.canonical (s.fingerprint (.provider g)) p)
    some s
  | none => do
    chk (s.canonical (s.fingerprint (.provider g)) (Propose.record b a g))
    some { s with proposals := s.proposals.put (s.fingerprint (.provider g)) (Propose.record b a g) }

def Propose.exec (b : Block) (a : AccountId) (g : Gov) : Prog Proposals Unit := do
  let w ← view
  require (w.fam.citizen a) .unauthorized
  require (g.valid w.fam.subjectOk) .malformed
  let s ← expect (Propose.next b a g w.fam) .policy
  setFam s

theorem Propose.ok_iff (b a g w w') : (Propose.exec b a g).run w = .ok ((), w') ↔
    w.fam.citizen a = true ∧ g.valid w.fam.subjectOk = true ∧
    ∃ s, Propose.next b a g w.fam = some s ∧ w' = { w with fam := s } := by
  isi_ok [Propose.exec]

theorem Propose.within (b a g) : (Propose.exec b a g).Within Effects.tables := by
  unfold Propose.exec; effects

/-- Only a bonded citizen proposes. -/
theorem Propose.authority {b a g w w'} (h : (Propose.exec b a g).run w = .ok ((), w')) :
    ∃ n, w.fam.citizens.get a = some n ∧ w.fam.bond ≤ n := by
  have hc := ((Propose.ok_iff ..).1 h).1
  unfold Proposals.citizen at hc
  cases hg : w.fam.citizens.get a with
  | none => rw [hg] at hc; simp at hc
  | some n => rw [hg] at hc; exact ⟨n, rfl, by simpa using hc⟩

/-- A proposal never changes an existing record and a new record starts in `proposed`. -/
theorem Propose.preserves {b a g w w'} (h : (Propose.exec b a g).run w = .ok ((), w')) {id p}
    (hp : w.fam.proposals.get id = some p) : w'.fam.proposals.get id = some p := by
  obtain ⟨_, _, s, hs, rfl⟩ := (Propose.ok_iff ..).1 h
  unfold Propose.next at hs
  split at hs
  · simp only [Option.bind_eq_bind, Option.bind_eq_some_iff, Option.some.injEq] at hs
    obtain ⟨_, _, _, _, rfl⟩ := hs
    exact hp
  · rename_i hn
    simp only [Option.bind_eq_bind, Option.bind_eq_some_iff, Option.some.injEq] at hs
    obtain ⟨_, _, rfl⟩ := hs
    simp only [Table.get_put]
    by_cases hid : w.fam.fingerprint (.provider g) = id
    · rw [hid, hp] at hn; cases hn
    · rw [if_neg hid]; exact hp

/-- **Finding.** Once a proposal for an action has left the open status (rejected, superseded or
enacted), the same action can never be proposed again: its identifier is the fingerprint of the action
alone and the retained record is final. Establishing an owner, removing it and establishing it again
is one such sequence. -/
theorem Propose.final_counterexample {b a g w w' p}
    (hp : w.fam.proposals.get (w.fam.fingerprint (.provider g)) = some p)
    (hs : p.status ≠ .proposed) : (Propose.exec b a g).run w ≠ .ok ((), w') := by
  intro h
  obtain ⟨_, _, s, hn, _⟩ := (Propose.ok_iff ..).1 h
  simp only [Propose.next, hp, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some,
    Proposals.canonical, Bool.and_eq_true, beq_iff_eq] at hn
  obtain ⟨_, _, _, ⟨⟨⟨_, h1⟩, _⟩, _⟩, _⟩ := hn
  exact hs h1

/-- Any sequence of proposals keeps every retained record. -/
inductive ProposeReach (init : World Proposals) : World Proposals → Prop where
  | init : ProposeReach init init
  | step {w w'} (b a g) : ProposeReach init w → (Propose.exec b a g).run w = .ok ((), w') →
      ProposeReach init w'

theorem propose_reachable {init w : World Proposals} (h : ProposeReach init w) {id p}
    (hp : init.fam.proposals.get id = some p) : w.fam.proposals.get id = some p := by
  induction h with
  | init => exact hp
  | step b a g _ hs ih => exact Propose.preserves hs ih

isi "iroha.instruction.v1::governance::ProposeSorafsProviderGovernance" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for gov::ProposeSorafsProviderGovernance",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn ensure_sorafs_provider_governance_proposer(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn ensure_certificate_only_proposal_status_v1(",
    "crates/iroha_core/src/state.rs::pub(crate) fn put_governance_proposal(",
    "crates/iroha_core/src/state.rs::pub(crate) fn storage_invariant_error(",
    "crates/iroha_data_model/src/isi/sorafs.rs::impl SorafsProviderGovernanceActionV1 {"]
  model := Propose.exec
  characterization := [Propose.ok_iff]
  effects := [Propose.within]
  authority := [Propose.authority]
  invariant := [Propose.preserves]
  property := [Propose.final_counterexample]

end Iroha.Isi.SorafsMarket.Admission
